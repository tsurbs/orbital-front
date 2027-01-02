//! Lightweight 3D Free-Roam Sector Flight Hub for Galactic Campaign Mode (PRD 069 Slice 3).
//!
//! Emits directly into `SceneSnapshot` when `GamePhase::Campaign` without touching `World`,
//! `AiController`, terrain colliders, foliage, or grass. Supports free-roam flight (`r <= 3,200 m`),
//! `2.2x` slipstream hyperlane cruise boost, arcade auto-banking on yaw, desktop KBM, Xbox gamepad,
//! and mobile touch Drag-to-Orbit + Tap-Planet-to-Autopilot-Cruise (`3-5 s`).

use crate::campaign::{
    CampaignState, MAX_LANES, MAX_PLANETS, PlanetOwner, PlanetPerk, PlanetTier,
    SECTOR_MAX_RADIUS_M, SUB_BRIDGE, SUB_ENGINES, SectorTopology,
};
use crate::math::{
    Mat4, Mat4Ext, PI, Quat, QuatExt, TAU, Vec2, Vec3, clamp, deg_to_rad, lerp, world_to_screen,
};
use crate::platform::gamepad::GamepadButton;
use crate::terrain_math::BiomeId;
use crate::types::{Faction, InputState, Key, MeshId, PointLight, RenderInstance, SceneSnapshot};

/// Orbital Drop Ring & approach activation range outside a planet's surface radius (`~600 m`).
pub const HUB_APPROACH_RANGE_M: f32 = 600.0;
/// Cruise speed multiplier while riding near a glowing slipstream hyperlane beam.
pub const HUB_SLIPSTREAM_BOOST: f32 = 2.2;
/// Hard point-light budget inside the 3D Sector Hub (`<= 20 <= MAX_POINT_LIGHTS = 32`).
pub const HUB_MAX_LIGHTS_BUDGET: usize = 20;
/// Hard total instance budget inside the 3D Sector Hub at `N = MAX_PLANETS = 24`.
pub const HUB_MAX_INSTANCES_BUDGET: usize = 399;

const SLIPSTREAM_CORRIDOR_RADIUS_M: f32 = 185.0;
const BASE_CRUISE_SPEED: f32 = 240.0;
const BOOST_CRUISE_SPEED: f32 = 385.0;
const IDLE_DRIFT_SPEED: f32 = 24.0;
const HUB_CAMERA_ALTITUDE: f32 = 4_500.0; // Triggers full deep-space stars & nebula in fs_sky

/// Semantic interaction returned by `CampaignHubState::step` for `Simulation` to dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HubStepOutcome {
    #[default]
    None,
    /// Player tapped/clicked a distant planet pin -> started cinematic autopilot cruise.
    StartedAutopilot(u8),
    /// Player arrived at a planet via autopilot or tapped/clicked a nearby planet to inspect.
    SelectedPlanet(u8),
    /// Player pressed Drop (`[E]`/`[Enter]`/`[A]`) while near or locked on a drop-ready planet.
    RequestDrop(u8),
    /// Player cancelled active autopilot cruise.
    CancelledAutopilot,
}

/// Lightweight stateful 3D Sector Flight Hub controller hoisted across `rebuild_map`.
#[derive(Debug, Clone)]
pub struct CampaignHubState {
    pub initialized: bool,
    pub ship_pos: Vec3,
    pub ship_vel: Vec3,
    pub ship_yaw: f32,
    pub ship_pitch: f32,
    pub ship_bank: f32,
    pub ship_speed: f32,
    pub throttle: f32,
    pub boosting: bool,
    pub in_slipstream: bool,
    pub slipstream_blend: f32,
    // Smooth drag-to-orbit camera offset (desktop & mobile touch)
    pub cam_orbit_yaw: f32,
    pub cam_orbit_pitch: f32,
    pub cam_eye: Vec3,
    pub cam_target: Vec3,
    pub cam_up: Vec3,
    pub cam_fov_deg: f32,
    // Tap-to-cruise cinematic autopilot (`3.0..5.0 s`)
    pub autopilot_target: Option<u8>,
    pub autopilot_elapsed: f32,
    pub autopilot_duration: f32,
    pub autopilot_start_pos: Vec3,
    pub autopilot_end_pos: Vec3,
    // Pointer tap vs drag-orbit disambiguation
    pub pointer_down: bool,
    pub pointer_drag_dist_px: f32,
    pub pointer_last_pos: Vec2,
    pub pointer_down_pin: Option<u8>,
    // Cached nearest approached planet & last projected 2D screen pins
    pub approached_node: Option<u8>,
    pub approach_dist_m: f32,
    pub pin_screen: [Option<Vec2>; MAX_PLANETS],
    pub pin_dist_m: [f32; MAX_PLANETS],
    pub pin_offscreen_angle: [Option<f32>; MAX_PLANETS],
}

impl Default for CampaignHubState {
    fn default() -> Self {
        Self {
            initialized: false,
            ship_pos: Vec3::new(0.0, 40.0, 420.0),
            ship_vel: Vec3::ZERO,
            ship_yaw: 0.0,
            ship_pitch: 0.0,
            ship_bank: 0.0,
            ship_speed: IDLE_DRIFT_SPEED,
            throttle: 0.2,
            boosting: false,
            in_slipstream: false,
            slipstream_blend: 0.0,
            cam_orbit_yaw: 0.0,
            cam_orbit_pitch: 0.0,
            cam_eye: Vec3::new(0.0, 48.0, 444.0),
            cam_target: Vec3::new(0.0, 40.0, 300.0),
            cam_up: Vec3::Y,
            cam_fov_deg: 70.0,
            autopilot_target: None,
            autopilot_elapsed: 0.0,
            autopilot_duration: 3.6,
            autopilot_start_pos: Vec3::ZERO,
            autopilot_end_pos: Vec3::ZERO,
            pointer_down: false,
            pointer_drag_dist_px: 0.0,
            pointer_last_pos: Vec2::ZERO,
            pointer_down_pin: None,
            approached_node: None,
            approach_dist_m: f32::INFINITY,
            pin_screen: [None; MAX_PLANETS],
            pin_dist_m: [0.0; MAX_PLANETS],
            pin_offscreen_angle: [None; MAX_PLANETS],
        }
    }
}

#[inline]
fn wrap_rad(mut a: f32) -> f32 {
    while a > PI {
        a -= TAU;
    }
    while a < -PI {
        a += TAU;
    }
    a
}

#[inline]
fn damp(cur: f32, target: f32, rate: f32, dt: f32) -> f32 {
    let t = 1.0 - (-rate * dt.max(0.0)).exp();
    lerp(cur, target, t)
}

#[inline]
fn damp_vec3(cur: Vec3, target: Vec3, rate: f32, dt: f32) -> Vec3 {
    let t = 1.0 - (-rate * dt.max(0.0)).exp();
    cur.lerp(target, t)
}

#[inline]
fn dir_to_yaw_pitch(dir: Vec3) -> (f32, f32) {
    let d = dir.normalize_or_zero();
    if d.length_squared() < 1e-6 {
        return (0.0, 0.0);
    }
    let yaw = (-d.x).atan2(-d.z);
    let pitch = clamp(d.y, -0.98, 0.98).asin();
    (yaw, pitch)
}

#[inline]
fn point_segment_dist_sq(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq < 1e-4 {
        return p.distance_squared(a);
    }
    let t = clamp((p - a).dot(ab) / len_sq, 0.0, 1.0);
    let proj = a + ab * t;
    p.distance_squared(proj)
}

#[inline]
fn planet_atmosphere_color(biome: BiomeId) -> [f32; 3] {
    match biome {
        BiomeId::RedCanyon => [0.96, 0.56, 0.28],
        BiomeId::CryoTundra => [0.46, 0.84, 1.00],
        BiomeId::VolcanicAsh => [1.00, 0.36, 0.14],
        BiomeId::VerdantHigh => [0.30, 0.78, 1.00],
        BiomeId::DuskSaltFlat => [0.94, 0.58, 0.74],
    }
}

#[inline]
fn owner_rgb(owner: PlanetOwner) -> [f32; 3] {
    match owner {
        PlanetOwner::Vanguard => [0.22, 0.72, 1.0],
        PlanetOwner::Dominion => [1.0, 0.26, 0.24],
        PlanetOwner::Neutral => [0.95, 0.82, 0.44],
    }
}

#[inline]
fn hub_sun_dir(topology: SectorTopology) -> Vec3 {
    match topology {
        SectorTopology::TwinArmSpiral => Vec3::new(0.48, 0.42, -0.77).normalize(),
        SectorTopology::RingNebula => Vec3::new(-0.52, 0.38, -0.76).normalize(),
        SectorTopology::ArchipelagoCluster => Vec3::new(0.62, 0.46, -0.64).normalize(),
        SectorTopology::SpineCorridor => Vec3::new(0.36, 0.54, -0.76).normalize(),
    }
}

#[inline]
fn hub_star_pos(topology: SectorTopology) -> Vec3 {
    match topology {
        SectorTopology::TwinArmSpiral | SectorTopology::RingNebula => Vec3::new(0.0, 120.0, 0.0),
        SectorTopology::ArchipelagoCluster => Vec3::new(420.0, 260.0, -520.0),
        SectorTopology::SpineCorridor => Vec3::new(0.0, 340.0, -680.0),
    }
}

#[inline]
fn push_inst(
    dst: &mut Vec<RenderInstance>,
    mesh: MeshId,
    pos: Vec3,
    rot: Quat,
    scale: [f32; 3],
    color: [f32; 4],
    material: [f32; 4],
) {
    dst.push(RenderInstance::new(
        mesh,
        Mat4::from_scale_rotation_translation(Vec3::from_array(scale), rot, pos),
        color,
        material,
        false,
    ));
}

impl CampaignHubState {
    /// Positions the player's starfighter in a cinematic chase-cam framing outside `node_idx`,
    /// right beside their flagship and angled across the planet's sunlit limb toward the galaxy.
    #[inline(never)]
    pub fn spawn_at_planet(&mut self, campaign: &CampaignState, node_idx: u8) {
        let n = (campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        if n == 0 {
            return;
        }
        let idx = (node_idx as usize).min(n - 1);
        let p = &campaign.galaxy.planets[idx];

        // Choose a scenic focus target (active defense raid, nearest drop-ready neighbor, or center)
        let mut focus_pos = Vec3::ZERO;
        if let Some(dn) = campaign.defense_node
            && (dn as usize) < n
            && dn as usize != idx
        {
            focus_pos = campaign.galaxy.planets[dn as usize].pos;
        } else {
            let mut best_d2 = f32::INFINITY;
            for i in 0..n {
                if i == idx {
                    continue;
                }
                let q = &campaign.galaxy.planets[i];
                let drop_bias = if campaign.is_planet_drop_ready(i) {
                    0.55
                } else {
                    1.0
                };
                let d2 = q.pos.distance_squared(p.pos) * drop_bias;
                if d2 < best_d2 {
                    best_d2 = d2;
                    focus_pos = q.pos;
                }
            }
        }

        let mut to_focus = (focus_pos - p.pos).normalize_or_zero();
        if to_focus.length_squared() < 1e-4 {
            to_focus = Vec3::NEG_Z;
        }
        let right = to_focus.cross(Vec3::Y).normalize_or_zero();
        let right = if right.length_squared() < 1e-4 {
            Vec3::X
        } else {
            right
        };

        // Spawn slightly behind & starboard of the planet so the planet frames the left/foreground
        // while the distant galaxy & slipstream lanes open up ahead!
        let offset_dir = (-to_focus * 0.45 + right * 0.85 + Vec3::Y * 0.26).normalize();
        let stand_off = p.radius_m + 210.0;
        let mut spawn_pos = p.pos + offset_dir * stand_off;
        if spawn_pos.length() > SECTOR_MAX_RADIUS_M - 80.0 {
            spawn_pos = spawn_pos.normalize() * (SECTOR_MAX_RADIUS_M - 80.0);
        }

        // Aim between the current planet's sunlit edge and the outgoing frontier lane
        let look_anchor = p.pos.lerp(focus_pos, 0.32) + Vec3::Y * 18.0;
        let (yaw, pitch) = dir_to_yaw_pitch(look_anchor - spawn_pos);

        self.initialized = true;
        self.ship_pos = spawn_pos;
        self.ship_yaw = yaw;
        self.ship_pitch = clamp(pitch, -0.45, 0.45);
        self.ship_bank = 0.0;
        self.ship_speed = 65.0;
        self.throttle = 0.25;
        self.boosting = false;
        self.in_slipstream = false;
        self.slipstream_blend = 0.0;
        self.cam_orbit_yaw = 0.0;
        self.cam_orbit_pitch = 0.0;
        self.autopilot_target = None;
        self.autopilot_elapsed = 0.0;
        self.pointer_down = false;
        self.pointer_drag_dist_px = 0.0;
        self.pointer_down_pin = None;

        let rot = Quat::from_euler_yxz(self.ship_yaw, self.ship_pitch, 0.0);
        self.ship_vel = rot.forward() * self.ship_speed;
        self.snap_chase_camera(1.0);
        self.update_nearest_approach(campaign);
    }

    /// Spawns the player's starfighter just outside `from_node` facing outward away from the planet
    /// with brisk forward cruise velocity (`~220 m/s`) after an orbital breakout warp-out (PRD 070).
    #[inline(never)]
    pub fn spawn_breakout_from_planet(&mut self, campaign: &CampaignState, from_node: u8) {
        let n = (campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        if n == 0 {
            return;
        }
        let idx = (from_node as usize).min(n - 1);
        let p = &campaign.galaxy.planets[idx];

        // Pick an outward direction aiming toward the next active raid or nearest drop-ready world
        let mut focus_pos = Vec3::ZERO;
        let mut found_focus = false;
        if let Some(dn) = campaign.defense_node
            && (dn as usize) < n
            && dn as usize != idx
        {
            focus_pos = campaign.galaxy.planets[dn as usize].pos;
            found_focus = true;
        } else {
            let mut best_d2 = f32::INFINITY;
            for i in 0..n {
                if i == idx {
                    continue;
                }
                let q = &campaign.galaxy.planets[i];
                let bias = if campaign.is_planet_drop_ready(i) {
                    0.45
                } else {
                    1.0
                };
                let d2 = q.pos.distance_squared(p.pos) * bias;
                if d2 < best_d2 {
                    best_d2 = d2;
                    focus_pos = q.pos;
                    found_focus = true;
                }
            }
        }

        let mut out_dir = if found_focus {
            (focus_pos - p.pos).normalize_or_zero()
        } else {
            (-p.pos).normalize_or_zero()
        };
        if out_dir.length_squared() < 1e-4 {
            out_dir = Vec3::NEG_Z;
        }
        // Slight upward inclination so the starfield & neighboring worlds open cleanly ahead
        let out_dir = (out_dir + Vec3::Y * 0.14).normalize();
        let stand_off = p.radius_m + 145.0;
        let mut spawn_pos = p.pos + out_dir * stand_off;
        if spawn_pos.length() > SECTOR_MAX_RADIUS_M - 80.0 {
            spawn_pos = spawn_pos.normalize() * (SECTOR_MAX_RADIUS_M - 80.0);
        }

        // Strictly face outward away from `from_node` so breakout bursts directly into the galaxy!
        let radial_out = (spawn_pos - p.pos).normalize_or_zero();
        let aim_dir = if radial_out.length_squared() > 1e-4 {
            radial_out
        } else {
            out_dir
        };
        let (yaw, pitch) = dir_to_yaw_pitch(aim_dir);

        self.initialized = true;
        self.ship_pos = spawn_pos;
        self.ship_yaw = yaw;
        self.ship_pitch = clamp(pitch, -0.45, 0.45);
        self.ship_bank = 0.0;
        self.ship_speed = 220.0;
        self.throttle = 0.72;
        self.boosting = false;
        self.in_slipstream = self.check_slipstream(campaign);
        self.slipstream_blend = if self.in_slipstream { 0.5 } else { 0.0 };
        self.cam_orbit_yaw = 0.0;
        self.cam_orbit_pitch = 0.0;
        self.autopilot_target = None;
        self.autopilot_elapsed = 0.0;
        self.pointer_down = false;
        self.pointer_drag_dist_px = 0.0;
        self.pointer_down_pin = None;

        let rot = Quat::from_euler_yxz(self.ship_yaw, self.ship_pitch, 0.0);
        self.ship_vel = rot.forward() * self.ship_speed;
        self.snap_chase_camera(1.0);
        self.update_nearest_approach(campaign);
    }

    /// Smoothly advances the starfighter forward along its outward breakout trajectory while the
    /// `0.45..1.30 s` reverse warp-out flash fades out inside the 3D Sector Hub (PRD 070).
    #[inline(never)]
    pub fn step_breakout_glide(&mut self, dt: f32, campaign: &CampaignState) {
        let rot = Quat::from_euler_yxz(self.ship_yaw, self.ship_pitch, 0.0);
        self.ship_vel = rot.forward() * self.ship_speed;
        self.ship_pos += self.ship_vel * dt;
        let r = self.ship_pos.length();
        if r > SECTOR_MAX_RADIUS_M - 40.0 {
            self.ship_pos = (self.ship_pos / r) * (SECTOR_MAX_RADIUS_M - 40.0);
        }
        self.in_slipstream = self.check_slipstream(campaign);
        self.slipstream_blend = damp(
            self.slipstream_blend,
            if self.in_slipstream { 1.0 } else { 0.0 },
            4.5,
            dt,
        );
        self.snap_chase_camera(dt);
        self.update_nearest_approach(campaign);
    }

    /// Starts a `3.0–5.0 s` cinematic autopilot cruise banking cleanly into `target_idx`'s orbital Drop Ring.
    #[inline(never)]
    pub fn start_autopilot(&mut self, campaign: &CampaignState, target_idx: u8) -> bool {
        let n = (campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        let idx = target_idx as usize;
        if idx >= n {
            return false;
        }
        let target = &campaign.galaxy.planets[idx];
        let mut from_target = (self.ship_pos - target.pos).normalize_or_zero();
        if from_target.length_squared() < 1e-4 {
            from_target = Vec3::new(0.6, 0.2, 0.77).normalize();
        }
        let standoff = target.radius_m + 225.0;
        let end_pos = target.pos + from_target * standoff + Vec3::Y * 22.0;
        let dist = self.ship_pos.distance(end_pos);
        // Scale duration smoothly across 3.0..5.0 s depending on sector leg length!
        let duration = clamp(3.0 + (dist / 1_400.0), 3.0, 5.0);

        self.autopilot_target = Some(target_idx);
        self.autopilot_elapsed = 0.0;
        self.autopilot_duration = duration;
        self.autopilot_start_pos = self.ship_pos;
        self.autopilot_end_pos = end_pos;
        self.cam_orbit_yaw = 0.0;
        self.cam_orbit_pitch = 0.0;
        true
    }

    /// Returns `0.0..=1.0` progress of active autopilot cruise (`0.0` when inactive).
    #[inline]
    pub fn autopilot_progress(&self) -> f32 {
        if self.autopilot_target.is_some() && self.autopilot_duration > 0.01 {
            clamp(self.autopilot_elapsed / self.autopilot_duration, 0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Returns `true` when `ship_pos` lies inside a glowing slipstream hyperlane boost corridor.
    #[inline(never)]
    pub fn check_slipstream(&self, campaign: &CampaignState) -> bool {
        let n = (campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        let lane_n = (campaign.galaxy.lane_count as usize).min(MAX_LANES);
        let max_sq = SLIPSTREAM_CORRIDOR_RADIUS_M * SLIPSTREAM_CORRIDOR_RADIUS_M;
        for &(a_u8, b_u8) in &campaign.galaxy.lanes[..lane_n] {
            let (a, b) = (a_u8 as usize, b_u8 as usize);
            if a >= n || b >= n {
                continue;
            }
            if point_segment_dist_sq(
                self.ship_pos,
                campaign.galaxy.planets[a].pos,
                campaign.galaxy.planets[b].pos,
            ) <= max_sq
            {
                return true;
            }
        }
        false
    }

    #[inline(never)]
    fn update_nearest_approach(&mut self, campaign: &CampaignState) {
        let n = (campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        let mut best: Option<(u8, f32)> = None;
        for (i, p) in campaign.galaxy.planets.iter().enumerate().take(n) {
            let surf_dist = (self.ship_pos.distance(p.pos) - p.radius_m).max(0.0);
            if surf_dist <= HUB_APPROACH_RANGE_M && best.is_none_or(|(_, bd)| surf_dist < bd) {
                best = Some((i as u8, surf_dist));
            }
        }
        if let Some((idx, d)) = best {
            self.approached_node = Some(idx);
            self.approach_dist_m = d;
        } else {
            self.approached_node = None;
            self.approach_dist_m = f32::INFINITY;
        }
    }

    #[inline(never)]
    fn snap_chase_camera(&mut self, dt: f32) {
        let ship_rot = Quat::from_euler_yxz(self.ship_yaw, self.ship_pitch, self.ship_bank);
        let cam_yaw = self.ship_yaw + self.cam_orbit_yaw;
        let cam_pitch = clamp(self.ship_pitch + self.cam_orbit_pitch, -0.82, 0.82);
        let cam_rot = Quat::from_euler_yxz(cam_yaw, cam_pitch, 0.0);
        let cam_fwd = cam_rot.forward();
        let cam_right = cam_rot.right();

        let speed_t = clamp((self.ship_speed - 120.0) / 420.0, 0.0, 1.0);
        let chase_dist = 24.5 + speed_t * 7.5 + self.slipstream_blend * 4.0;
        let chase_up = 6.2;

        let desired_eye = self.ship_pos - cam_fwd * chase_dist + Vec3::Y * chase_up
            - cam_right * (self.ship_bank * 2.4);
        let desired_target = self.ship_pos + cam_fwd * 140.0 + Vec3::Y * 1.4;
        let desired_up =
            Quat::from_euler_yxz(cam_yaw, cam_pitch * 0.35, self.ship_bank * 0.18).up();
        let desired_fov = 70.0 + speed_t * 10.0 + self.slipstream_blend * 8.0;

        if dt >= 0.99 {
            self.cam_eye = desired_eye;
            self.cam_target = desired_target;
            self.cam_up = desired_up;
            self.cam_fov_deg = desired_fov;
        } else {
            self.cam_eye = damp_vec3(self.cam_eye, desired_eye, 12.0, dt);
            self.cam_target = damp_vec3(self.cam_target, desired_target, 16.0, dt);
            self.cam_up = damp_vec3(self.cam_up, desired_up, 10.0, dt).normalize_or_zero();
            if self.cam_up.length_squared() < 1e-4 {
                self.cam_up = ship_rot.up();
            }
            self.cam_fov_deg = damp(self.cam_fov_deg, desired_fov, 8.0, dt);
        }
    }

    /// Computes exact `(view_proj, cam_fwd, cam_right)` for current hub camera and projects all `N`
    /// planets into normalized `[0..1] x [0..1]` screen coordinates + offscreen edge bearings.
    #[inline(never)]
    pub fn project_planet_pins(&mut self, campaign: &CampaignState, aspect: f32) {
        let aspect = aspect.max(0.1);
        let view = Mat4::look_at_rh(self.cam_eye, self.cam_target, self.cam_up);
        let proj = Mat4::perspective_rev_z(deg_to_rad(self.cam_fov_deg), aspect, 0.25, 45_000.0);
        let view_proj = proj * view;

        let cam_fwd = (self.cam_target - self.cam_eye).normalize_or_zero();
        let mut cam_right = cam_fwd.cross(self.cam_up);
        if cam_right.length_squared() < 1e-6 {
            cam_right = cam_fwd.cross(Vec3::Y);
        }
        cam_right = cam_right.normalize_or_zero();

        let n = (campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        for i in 0..MAX_PLANETS {
            if i >= n {
                self.pin_screen[i] = None;
                self.pin_dist_m[i] = 0.0;
                self.pin_offscreen_angle[i] = None;
                continue;
            }
            let p = &campaign.galaxy.planets[i];
            let anchor = p.pos + Vec3::Y * (p.radius_m * 0.28);
            self.pin_dist_m[i] = (self.ship_pos.distance(p.pos) - p.radius_m).max(0.0);

            if let Some(sp) = world_to_screen(&view_proj, anchor, 1.0, 1.0)
                && (0.02..=0.98).contains(&sp.x)
                && (0.04..=0.96).contains(&sp.y)
            {
                self.pin_screen[i] = Some(Vec2::new(sp.x, sp.y));
                self.pin_offscreen_angle[i] = None;
            } else {
                self.pin_screen[i] = None;
                let rel = anchor - self.cam_eye;
                let rx = rel.dot(cam_right);
                let rz = rel.dot(cam_fwd).min(-1e-4);
                self.pin_offscreen_angle[i] = Some(rx.atan2(rz));
            }
        }
    }

    /// Hit-tests projected 2D planet pins in logical coordinates (`vw x vh`).
    #[inline(never)]
    pub fn hit_test_pin(
        &self,
        campaign: &CampaignState,
        mp_logical: Vec2,
        vw: f32,
        vh: f32,
        touch_mode: bool,
    ) -> Option<u8> {
        let n = (campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        let hit_r = if touch_mode { 44.0f32 } else { 32.0f32 };
        let hit_r_sq = hit_r * hit_r;
        let mut best: Option<(u8, f32)> = None;
        for (i, pin) in self.pin_screen.iter().enumerate().take(n) {
            let Some(norm) = *pin else {
                continue;
            };
            let px = Vec2::new(norm.x * vw, norm.y * vh);
            let d2 = (px - mp_logical).length_squared();
            if d2 <= hit_r_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                best = Some((i as u8, d2));
            }
        }
        best.map(|(i, _)| i)
    }

    /// Advances free-roam flight, slipstream boost, mobile drag-orbit, tap-to-cruise autopilot,
    /// and planet collision/sector boundary constraints for one simulation tick.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub fn step(
        &mut self,
        dt: f32,
        campaign: &CampaignState,
        input: &InputState,
        selected_node: u8,
        ui_consumed_click: bool,
        vw: f32,
        vh: f32,
        scale: f32,
    ) -> HubStepOutcome {
        let n = (campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        if n == 0 {
            return HubStepOutcome::None;
        }
        if !self.initialized {
            self.spawn_at_planet(campaign, campaign.player_node);
        }

        let aspect = (input.window_width.max(1) as f32) / (input.window_height.max(1) as f32);
        // Ensure pin projections are fresh before tap/click hit-testing
        self.project_planet_pins(campaign, aspect);

        let gp = &input.gamepad;
        let mut outcome = HubStepOutcome::None;

        // 1. Pointer Drag-to-Orbit & Clean Tap-Planet-to-Autopilot-Cruise (Desktop + Mobile Touch)
        if input.mouse_left_pressed && !ui_consumed_click {
            self.pointer_down = true;
            self.pointer_drag_dist_px = 0.0;
            self.pointer_last_pos = input.mouse_pos;
            let mp_log = input.mouse_pos / scale.max(0.5);
            self.pointer_down_pin = self.hit_test_pin(campaign, mp_log, vw, vh, input.using_touch);
        }

        let mut drag_delta = Vec2::ZERO;
        if self.pointer_down && input.mouse_left_down {
            let pos_delta = input.mouse_pos - self.pointer_last_pos;
            self.pointer_last_pos = input.mouse_pos;
            let raw = if input.mouse_delta.length_squared() > pos_delta.length_squared() {
                input.mouse_delta
            } else {
                pos_delta
            };
            self.pointer_drag_dist_px += raw.length();
            if self.pointer_drag_dist_px > 5.0 || raw.length() > 1.5 {
                drag_delta = raw;
            }
        } else if input.mouse_right_down {
            drag_delta = input.mouse_delta;
        }

        // Pointer release -> clean tap/click hit-tests 3D projected planet pins!
        if self.pointer_down && !input.mouse_left_down {
            let was_clean_tap = self.pointer_drag_dist_px <= 14.0;
            let down_pin = self.pointer_down_pin.take();
            self.pointer_down = false;
            self.pointer_drag_dist_px = 0.0;
            if was_clean_tap && !ui_consumed_click {
                let mp_log = input.mouse_pos / scale.max(0.5);
                let tapped = down_pin
                    .or_else(|| self.hit_test_pin(campaign, mp_log, vw, vh, input.using_touch));
                if let Some(p_idx) = tapped {
                    let p = &campaign.galaxy.planets[p_idx as usize];
                    let surf_dist = (self.ship_pos.distance(p.pos) - p.radius_m).max(0.0);
                    if surf_dist > 340.0 {
                        // Distant planet -> 3-5 s cinematic autopilot cruise!
                        self.start_autopilot(campaign, p_idx);
                        outcome = HubStepOutcome::StartedAutopilot(p_idx);
                    } else {
                        // Already in orbit -> select/inspect (or offer instant DROP IN)
                        self.autopilot_target = None;
                        outcome = HubStepOutcome::SelectedPlanet(p_idx);
                    }
                }
            }
        }

        // Apply Drag-to-Orbit camera & gentle nose steer
        let mut manual_steer_override = false;
        if drag_delta.length_squared() > 0.01 {
            manual_steer_override = true;
            let sens = if input.using_touch { 0.0052 } else { 0.0042 };
            if input.using_touch {
                // Touch drag smoothly orbits camera AND turns starfighter heading across the starfield
                self.ship_yaw = wrap_rad(self.ship_yaw - drag_delta.x * sens);
                self.ship_pitch = clamp(self.ship_pitch - drag_delta.y * sens * 0.72, -0.68, 0.68);
                self.cam_orbit_yaw =
                    clamp(self.cam_orbit_yaw - drag_delta.x * sens * 0.35, -0.55, 0.55);
                self.cam_orbit_pitch = clamp(
                    self.cam_orbit_pitch - drag_delta.y * sens * 0.30,
                    -0.36,
                    0.42,
                );
            } else {
                // Desktop drag orbits camera smoothly and gently steers ship
                self.cam_orbit_yaw = wrap_rad(self.cam_orbit_yaw - drag_delta.x * sens);
                self.cam_orbit_pitch = clamp(
                    self.cam_orbit_pitch - drag_delta.y * sens * 0.8,
                    -0.65,
                    0.65,
                );
            }
        } else {
            // Gently recenter orbit offset when flying forward
            let recenter_rate = if input.using_touch { 2.4 } else { 1.8 };
            if !self.pointer_down && !input.mouse_right_down {
                self.cam_orbit_yaw = damp(self.cam_orbit_yaw, 0.0, recenter_rate, dt);
                self.cam_orbit_pitch = damp(self.cam_orbit_pitch, 0.0, recenter_rate, dt);
            }
        }

        // 2. Read Free-Roam Flight Inputs (KBM + Gamepad; zero Q/E roll collision!)
        let kbm_fwd = f32::from(input.is_down(Key::W) || input.is_down(Key::Up))
            - f32::from(input.is_down(Key::S) || input.is_down(Key::Down));
        let kbm_yaw = f32::from(input.is_down(Key::A) || input.is_down(Key::Left))
            - f32::from(input.is_down(Key::D) || input.is_down(Key::Right));
        let kbm_vert = f32::from(input.is_down(Key::Space)) - f32::from(input.is_down(Key::Ctrl));
        let kbm_boost = input.is_down(Key::Shift);

        let gp_yaw = if gp.move_stick.x.abs() > 0.05 {
            -gp.move_stick.x
        } else {
            0.0
        };
        let gp_pitch = if gp.move_stick.y.abs() > 0.05 {
            gp.move_stick.y
        } else {
            0.0
        };
        let gp_boost = gp.rt > 0.25;
        let gp_brake = gp.lt > 0.25;
        if gp.look_stick.x.abs() > 0.05 || gp.look_stick.y.abs() > 0.05 {
            self.cam_orbit_yaw = wrap_rad(self.cam_orbit_yaw - gp.look_stick.x * 2.1 * dt);
            self.cam_orbit_pitch = clamp(
                self.cam_orbit_pitch - gp.look_stick.y * 1.4 * dt,
                -0.62,
                0.62,
            );
        }

        let yaw_input = clamp(kbm_yaw + gp_yaw, -1.0, 1.0);
        let pitch_input = clamp(kbm_vert * 0.7 + gp_pitch * 0.85, -1.0, 1.0);
        let thrust_input = clamp(
            kbm_fwd + f32::from(gp_boost) - f32::from(gp_brake),
            -1.0,
            1.0,
        );
        let boost_held = kbm_boost || gp_boost;

        if yaw_input.abs() > 0.05 || thrust_input.abs() > 0.05 || pitch_input.abs() > 0.05 {
            manual_steer_override = true;
        }

        // Manual flight input cancels autopilot cleanly
        if manual_steer_override
            && self.autopilot_target.is_some()
            && !matches!(outcome, HubStepOutcome::StartedAutopilot(_))
        {
            self.autopilot_target = None;
            if outcome == HubStepOutcome::None {
                outcome = HubStepOutcome::CancelledAutopilot;
            }
        }

        // 3. Step Autopilot Cruise OR Free-Roam Flight Physics
        if let Some(ap_idx) = self.autopilot_target {
            if (ap_idx as usize) >= n {
                self.autopilot_target = None;
            } else {
                self.autopilot_elapsed += dt;
                let t = clamp(
                    self.autopilot_elapsed / self.autopilot_duration.max(0.5),
                    0.0,
                    1.0,
                );
                let s = t * t * (3.0 - 2.0 * t); // smoothstep position interpolation

                // Add a gentle cinematic lateral/vertical arc so the ship banks cleanly around obstacles
                let chord = self.autopilot_end_pos - self.autopilot_start_pos;
                let chord_len = chord.length().max(1.0);
                let side = chord.cross(Vec3::Y).normalize_or_zero();
                let arc_h = (chord_len * 0.10).clamp(35.0, 180.0);
                let arc = (t * PI).sin();
                let next_pos = self.autopilot_start_pos.lerp(self.autopilot_end_pos, s)
                    + side * (arc * arc_h * 0.45)
                    + Vec3::Y * (arc * arc_h * 0.25);

                let move_delta = next_pos - self.ship_pos;
                let inst_speed = move_delta.length() / dt.max(1e-4);
                let target_planet = &campaign.galaxy.planets[ap_idx as usize];
                let look_dir = if t > 0.78 {
                    (target_planet.pos - next_pos).normalize_or_zero()
                } else if move_delta.length_squared() > 1e-4 {
                    move_delta.normalize()
                } else {
                    (target_planet.pos - next_pos).normalize_or_zero()
                };
                let (want_yaw, want_pitch) = dir_to_yaw_pitch(look_dir);
                let dyaw = wrap_rad(want_yaw - self.ship_yaw);
                self.ship_yaw = wrap_rad(self.ship_yaw + dyaw * clamp(dt * 7.5, 0.0, 1.0));
                self.ship_pitch = damp(self.ship_pitch, clamp(want_pitch, -0.55, 0.55), 6.5, dt);
                let want_bank = clamp(-dyaw * 0.85, -0.58, 0.58);
                self.ship_bank = damp(self.ship_bank, want_bank, 7.0, dt);

                self.ship_pos = next_pos;
                self.ship_vel = if dt > 1e-4 {
                    move_delta / dt
                } else {
                    Vec3::ZERO
                };
                self.ship_speed = damp(self.ship_speed, inst_speed.clamp(60.0, 720.0), 8.0, dt);
                self.boosting = t > 0.08 && t < 0.82;
                self.in_slipstream = t > 0.12 && t < 0.80;
                self.throttle = if self.boosting { 0.95 } else { 0.45 };

                if t >= 1.0 {
                    self.autopilot_target = None;
                    self.boosting = false;
                    self.ship_speed = 55.0;
                    outcome = HubStepOutcome::SelectedPlanet(ap_idx);
                }
            }
        } else {
            // Free-roam starfighter flight with arcade auto-bank on yaw
            let yaw_rate = yaw_input * 1.65;
            self.ship_yaw = wrap_rad(self.ship_yaw + yaw_rate * dt);
            self.ship_pitch = clamp(self.ship_pitch + pitch_input * 1.25 * dt, -0.72, 0.72);
            if pitch_input.abs() < 0.05 && !input.using_touch {
                // Gentle pitch stabilization back toward the ecliptic plane
                self.ship_pitch = damp(self.ship_pitch, 0.0, 0.7, dt);
            }

            // Arcade auto-bank on yaw (zero Q/E roll needed!)
            let drag_bank = if input.using_touch && drag_delta.x.abs() > 0.1 {
                clamp(drag_delta.x * 0.012, -0.45, 0.45)
            } else {
                0.0
            };
            let target_bank = clamp(yaw_input * 0.52 + drag_bank, -0.58, 0.58);
            self.ship_bank = damp(self.ship_bank, target_bank, 8.5, dt);

            let near_lane = self.check_slipstream(campaign);
            let active_thrust = thrust_input > 0.05 || boost_held;
            self.in_slipstream = near_lane && (active_thrust || self.ship_speed > 95.0);
            self.boosting = boost_held && thrust_input >= 0.0;

            let slip_mul = if self.in_slipstream {
                HUB_SLIPSTREAM_BOOST
            } else {
                1.0
            };
            let target_speed = if self.boosting {
                BOOST_CRUISE_SPEED * slip_mul
            } else if thrust_input > 0.05 {
                BASE_CRUISE_SPEED * thrust_input * slip_mul
            } else if thrust_input < -0.05 {
                0.0
            } else {
                IDLE_DRIFT_SPEED
            };
            let accel_rate = if thrust_input < -0.05 { 5.5 } else { 3.6 };
            self.ship_speed = damp(self.ship_speed, target_speed, accel_rate, dt);
            self.throttle = clamp(self.ship_speed / (BOOST_CRUISE_SPEED * 1.4), 0.12, 1.0);

            let rot = Quat::from_euler_yxz(self.ship_yaw, self.ship_pitch, 0.0);
            let fwd = rot.forward();
            self.ship_vel = fwd * self.ship_speed;
            self.ship_pos += self.ship_vel * dt;

            // Soft sector rim clamp (`r <= SECTOR_MAX_RADIUS_M = 3,200 m`)
            let r = self.ship_pos.length();
            if r > SECTOR_MAX_RADIUS_M {
                self.ship_pos = (self.ship_pos / r) * SECTOR_MAX_RADIUS_M;
            }
        }

        // 4. Keep starfighter outside every planet's atmosphere sphere
        for p in &campaign.galaxy.planets[..n] {
            let delta = self.ship_pos - p.pos;
            let dist = delta.length();
            let min_r = p.radius_m + 38.0;
            if dist < min_r {
                let nrm = if dist > 1e-3 { delta / dist } else { Vec3::Y };
                self.ship_pos = p.pos + nrm * min_r;
            }
        }

        self.slipstream_blend = damp(
            self.slipstream_blend,
            if self.in_slipstream { 1.0 } else { 0.0 },
            4.5,
            dt,
        );
        self.snap_chase_camera(dt);
        self.update_nearest_approach(campaign);
        self.project_planet_pins(campaign, aspect);

        // 5. Drop / Land / Cruise hotkey (`[E]` / `[Enter]` / Gamepad `[A]`)
        if outcome == HubStepOutcome::None
            && (input.just_pressed(Key::E)
                || input.just_pressed(Key::Enter)
                || gp.pressed(GamepadButton::A))
        {
            if let Some(app_idx) = self.approached_node
                && campaign.is_planet_landable(app_idx as usize)
            {
                outcome = HubStepOutcome::RequestDrop(app_idx);
            } else if (selected_node as usize) < n {
                let p = &campaign.galaxy.planets[selected_node as usize];
                let surf_dist = (self.ship_pos.distance(p.pos) - p.radius_m).max(0.0);
                if surf_dist <= HUB_APPROACH_RANGE_M
                    && campaign.is_planet_landable(selected_node as usize)
                {
                    outcome = HubStepOutcome::RequestDrop(selected_node);
                } else if surf_dist > HUB_APPROACH_RANGE_M {
                    self.start_autopilot(campaign, selected_node);
                    outcome = HubStepOutcome::StartedAutopilot(selected_node);
                }
            }
        }

        outcome
    }

    /// Emits the complete lightweight 3D Sector Flight Hub `SceneSnapshot` directly from
    /// `CampaignState` + `CampaignHubState` without touching `World` or grass.
    ///
    /// Strictly bounded at `N = MAX_PLANETS (24)`:
    /// - `lights.len() <= HUB_MAX_LIGHTS_BUDGET (20)` (`<= MAX_POINT_LIGHTS = 32`)
    /// - `opaque.len() + additive.len() <= HUB_MAX_INSTANCES_BUDGET (< 400)`
    #[inline(never)]
    pub fn build_hub_snapshot(
        &self,
        campaign: &CampaignState,
        selected_node: u8,
        time: f32,
    ) -> SceneSnapshot {
        let n = (campaign.galaxy.planet_count as usize).min(MAX_PLANETS);
        let lane_n = (campaign.galaxy.lane_count as usize).min(MAX_LANES);
        let sun_dir = hub_sun_dir(campaign.galaxy.topology);
        let star_pos = hub_star_pos(campaign.galaxy.topology);

        let warp = &campaign.warp;
        let base_fov = self.cam_fov_deg;
        let fov_deg = if warp.active {
            warp.fov_deg(base_fov)
        } else {
            base_fov
        };
        let hub_speed_fx = clamp(
            self.slipstream_blend * 0.52 + if self.boosting { 0.28 } else { 0.0 },
            0.0,
            0.78,
        );
        let speed_factor = if warp.active {
            hub_speed_fx.max(warp.speed_factor())
        } else {
            hub_speed_fx
        };

        let mut snap = SceneSnapshot {
            camera_eye: self.cam_eye,
            camera_target: self.cam_target,
            camera_up: self.cam_up,
            camera_fov_deg: fov_deg,
            camera_altitude: HUB_CAMERA_ALTITUDE,
            sun_dir,
            sun_color: [1.0, 0.94, 0.86],
            biome_uniforms: [
                [0.008, 0.014, 0.036, 0.0],
                [0.06, 0.14, 0.26, 0.0],
                [0.55, 0.65, 0.82, 0.0],
                [0.01, 0.03, 0.08, 0.4],
            ],
            weather_params: [0.0; 4],
            wind_params: [0.0; 4],
            grass_pushers: [[0.0; 4]; 4],
            opaque: Vec::with_capacity(180),
            additive: Vec::with_capacity(180),
            lights: Vec::with_capacity(HUB_MAX_LIGHTS_BUDGET),
            time,
            reentry_intensity: if warp.active {
                warp.reentry_intensity()
            } else {
                0.0
            },
            damage_flash: 0.0,
            speed_factor,
            ..SceneSnapshot::default()
        };

        const MAT_HUB_PLANET: [f32; 4] = [0.04, 0.86, 0.0, 0.0]; // did == 0 vertex-colored biome sphere
        const MAT_CRUISER: [f32; 4] = [0.65, 0.36, 0.0, 4.0];
        const MAT_SHIP: [f32; 4] = [0.66, 0.26, 0.0, 15.0];
        const MAT_ROCK: [f32; 4] = [0.08, 0.88, 0.0, 13.0];

        // Sort planet indices by distance to camera/ship so nearest planets get lights, surface pins,
        // and full asteroid belts while staying strictly within N=24 budgets.
        let mut order: [(usize, f32); MAX_PLANETS] = [(0, f32::INFINITY); MAX_PLANETS];
        for (i, slot) in order.iter_mut().enumerate().take(n) {
            let d2 = campaign.galaxy.planets[i]
                .pos
                .distance_squared(self.ship_pos);
            *slot = (i, d2);
        }
        // Compact in-place insertion sort on <= 24 elements (zero sort_by bloat!)
        for i in 1..n {
            let key = order[i];
            let mut j = i;
            while j > 0 && order[j - 1].1 > key.1 {
                order[j] = order[j - 1];
                j -= 1;
            }
            order[j] = key;
        }

        // 1. Central Sector Star / Nebula Core Glow + Key PointLight
        push_inst(
            &mut snap.additive,
            MeshId::ExplosionSphere,
            star_pos,
            Quat::IDENTITY,
            [42.0, 42.0, 42.0],
            [1.0, 0.92, 0.72, 0.92],
            [0.0, 1.0, 3.4, 3.0],
        );
        let flip_south = Quat::from_rotation_x(PI);
        for &hemi_rot in &[Quat::IDENTITY, flip_south] {
            push_inst(
                &mut snap.additive,
                MeshId::ShieldDome,
                star_pos,
                hemi_rot,
                [108.0, 108.0, 108.0],
                [0.98, 0.64, 0.30, 0.13],
                [0.0, 0.3, 1.25, 3.0],
            );
        }
        snap.lights
            .push(PointLight::new(star_pos, 1400.0, [1.0, 0.88, 0.68], 4.2));

        // 2. Slipstream Hyperlane Beams (`Cylinder` between connected planets)
        let enemy_owner = campaign.enemy_owner();
        let has_sensor = campaign.player_has_perk(PlanetPerk::SensorRelay);
        for &(a_u8, b_u8) in &campaign.galaxy.lanes[..lane_n] {
            let (a, b) = (a_u8 as usize, b_u8 as usize);
            if a >= n || b >= n {
                continue;
            }
            let pa = &campaign.galaxy.planets[a];
            let pb = &campaign.galaxy.planets[b];
            let diff = pb.pos - pa.pos;
            let total_len = diff.length();
            let trim_a = pa.radius_m * 1.18;
            let trim_b = pb.radius_m * 1.18;
            let beam_len = total_len - trim_a - trim_b;
            if beam_len < 20.0 {
                continue;
            }
            let dir = diff / total_len;
            let start = pa.pos + dir * trim_a;
            let end = pb.pos - dir * trim_b;
            let mid = (start + end) * 0.5;
            let rot = Quat::from_rotation_arc(Vec3::Y, dir);

            let is_sensor_lane = has_sensor
                && campaign.ai_target_node.is_some_and(|t| {
                    let tu = t as usize;
                    (a == tu && campaign.owners[b] == enemy_owner)
                        || (b == tu && campaign.owners[a] == enemy_owner)
                });
            let near_ship = point_segment_dist_sq(self.ship_pos, pa.pos, pb.pos)
                <= SLIPSTREAM_CORRIDOR_RADIUS_M * SLIPSTREAM_CORRIDOR_RADIUS_M;
            let pulse = 0.82 + 0.18 * (time * 3.2 + (a as f32) * 0.7).sin();

            let (rgb, alpha, width, em) = if is_sensor_lane {
                ([1.0, 0.62, 0.16], 0.42 * pulse, 7.5, 2.5 * pulse)
            } else if near_ship {
                ([0.36, 0.94, 1.0], 0.48 * pulse, 8.0, 2.8 * pulse)
            } else if campaign.owners[a] == campaign.player_owner()
                && campaign.owners[b] == campaign.player_owner()
            {
                ([0.24, 0.76, 1.0], 0.24, 5.2, 1.75)
            } else if campaign.owners[a] == enemy_owner && campaign.owners[b] == enemy_owner {
                ([1.0, 0.28, 0.24], 0.22, 5.0, 1.65)
            } else {
                ([0.52, 0.84, 0.96], 0.20, 4.6, 1.55)
            };
            push_inst(
                &mut snap.additive,
                MeshId::Cylinder,
                mid,
                rot,
                [width, beam_len, width],
                [rgb[0], rgb[1], rgb[2], alpha],
                [0.0, 1.0, em, 3.0],
            );
        }

        // 3. All N Biome Planets + Dual Atmosphere Halos + Planetary & Ownership Rings + Asteroids
        let mut asteroids_emitted = 0usize;
        const MAX_HUB_ASTEROIDS: usize = 92;
        let mut cruisers_emitted = 0usize;
        const MAX_HUB_CRUISERS: usize = 8;
        let mut planet_lights_emitted = 0usize;
        const MAX_PLANET_LIGHTS: usize = 6;

        for (rank, &(i, dist_sq)) in order.iter().enumerate().take(n) {
            let p = &campaign.galaxy.planets[i];
            let owner = campaign.owners[i];
            let r = p.radius_m;
            let tilt_rot = Quat::from_rotation_z(p.axial_tilt_rad);
            let spin_rot = Quat::from_rotation_y(p.spin_phase + time * 0.045);
            let planet_rot = tilt_rot * spin_rot;

            // Vertex-colored biome sphere (`MeshId::HubPlanet*`, `44..=48`, `did == 0`)
            let tint = [p.tint_jitter[0], p.tint_jitter[1], p.tint_jitter[2], 1.0];
            push_inst(
                &mut snap.opaque,
                MeshId::hub_planet(p.biome),
                p.pos,
                planet_rot,
                [r, r, r],
                tint,
                MAT_HUB_PLANET,
            );

            // Dual translucent additive `MeshId::ShieldDome` atmosphere halos (`1.06x` north + south hemispheres!)
            let atm = planet_atmosphere_color(p.biome);
            for &hemi_rot in &[tilt_rot, tilt_rot * flip_south] {
                push_inst(
                    &mut snap.additive,
                    MeshId::ShieldDome,
                    p.pos,
                    hemi_rot,
                    [r * 1.06, r * 1.06, r * 1.06],
                    [atm[0], atm[1], atm[2], 0.14],
                    [0.0, 0.25, 1.22, 3.0],
                );
            }

            // Optional Planetary Dust / Cryo Ring aligned to axial tilt
            if p.has_ring {
                let ring_col = if p.ring_is_cryo {
                    [0.58, 0.84, 1.0, 0.14]
                } else {
                    [0.86, 0.68, 0.44, 0.14]
                };
                push_inst(
                    &mut snap.additive,
                    MeshId::Cylinder,
                    p.pos,
                    tilt_rot,
                    [r * 3.10, r * 0.012, r * 3.10],
                    ring_col,
                    [0.0, 0.8, 0.55, 3.0],
                );
            }

            // Equatorial Ownership Ring (shows Vanguard / Dominion / Neutral control at a glance)
            let own_rgb = owner_rgb(owner);
            let is_sel = i as u8 == selected_node;
            let is_app = self.approached_node == Some(i as u8);
            if owner != PlanetOwner::Neutral || is_sel || is_app {
                let ring_alpha = if is_sel || is_app { 0.34 } else { 0.18 };
                let ring_w = if is_sel || is_app { r * 2.42 } else { r * 2.28 };
                push_inst(
                    &mut snap.additive,
                    MeshId::Cylinder,
                    p.pos,
                    tilt_rot,
                    [ring_w, r * 0.012, ring_w],
                    [own_rgb[0], own_rgb[1], own_rgb[2], ring_alpha],
                    [0.0, 1.0, if is_sel || is_app { 1.9 } else { 1.25 }, 3.0],
                );
            }

            // Budgeted Orbiting Asteroid Belt (`0..18` rocks per planet, LOD-capped for N=24)
            let rock_budget = if rank < 4 {
                (p.asteroid_belt_count as usize).min(12)
            } else if dist_sq < 1_700.0 * 1_700.0 {
                (p.asteroid_belt_count as usize).min(4)
            } else {
                (p.asteroid_belt_count as usize).min(2)
            };
            let allowed_rocks =
                rock_budget.min(MAX_HUB_ASTEROIDS.saturating_sub(asteroids_emitted));
            for ri in 0..allowed_rocks {
                let frac = (ri as f32) / (allowed_rocks.max(1) as f32);
                let ang = frac * TAU + p.spin_phase * 2.3 + time * (0.08 + (ri % 3) as f32 * 0.02);
                let belt_r = r * (1.42 + ((ri * 17) % 10) as f32 * 0.055);
                let elev = (((ri * 13) % 7) as f32 - 3.0) * (r * 0.055);
                let local = Vec3::new(ang.cos() * belt_r, elev, ang.sin() * belt_r);
                let rock_pos = p.pos + tilt_rot.mul_vec3(local);
                let rock_rot =
                    Quat::from_euler_yxz(ang + time * 0.35, (ri as f32) * 0.9, (ri as f32) * 0.5);
                let rs = 4.5 + ((ri * 7) % 5) as f32 * 1.9;
                push_inst(
                    &mut snap.opaque,
                    MeshId::Asteroid,
                    rock_pos,
                    rock_rot,
                    [rs, rs * 0.85, rs * 1.12],
                    [0.54, 0.50, 0.46, 1.0],
                    MAT_ROCK,
                );
                asteroids_emitted += 1;
            }

            // Orbiting Capital Cruiser Fleet Tokens (Player flagship + Enemy flagship + Core patrols)
            let is_player_flag = i as u8 == campaign.player_node;
            let is_enemy_flag = i as u8 == campaign.enemy_node;
            let show_patrol = !is_player_flag
                && !is_enemy_flag
                && owner != PlanetOwner::Neutral
                && p.tier != PlanetTier::Frontier
                && cruisers_emitted + 2 < MAX_HUB_CRUISERS;
            if (is_player_flag || is_enemy_flag || show_patrol)
                && cruisers_emitted < MAX_HUB_CRUISERS
            {
                let fleet_fac = if is_player_flag {
                    campaign.player_faction
                } else if is_enemy_flag {
                    campaign.player_faction.enemy()
                } else {
                    owner.to_faction()
                };
                let c_scale = if is_player_flag || is_enemy_flag {
                    0.22 // ~92 m flagship token!
                } else {
                    0.14 // ~59 m patrol cruiser
                };
                let orbit_ang = if is_player_flag {
                    // Anchor player flagship visibly near player spawn!
                    let rel = self.ship_pos - p.pos;
                    rel.z.atan2(rel.x) - 0.32
                } else {
                    p.spin_phase + time * 0.14 + (i as f32) * 1.1
                };
                let orbit_r = r + 108.0;
                let c_pos = p.pos
                    + Vec3::new(
                        orbit_ang.cos() * orbit_r,
                        r * 0.18 + (time * 0.6 + i as f32).sin() * 4.0,
                        orbit_ang.sin() * orbit_r,
                    );
                let tangent = Vec3::new(-orbit_ang.sin(), 0.0, orbit_ang.cos());
                let mut c_rot = Quat::looking_to(tangent, Vec3::Y);
                // Show visible 6-deg Engine list when player flagship is carrying engine scars!
                if is_player_flag && (campaign.player_flagship.offline_sub_mask & SUB_ENGINES) != 0
                {
                    c_rot *= Quat::from_rotation_z(deg_to_rad(6.0));
                }
                let c_tint = if fleet_fac == Faction::Vanguard {
                    [0.88, 0.93, 1.0, 1.0]
                } else {
                    [0.64, 0.56, 0.60, 1.0]
                };
                push_inst(
                    &mut snap.opaque,
                    MeshId::CapitalCruiserHull,
                    c_pos,
                    c_rot,
                    [c_scale; 3],
                    c_tint,
                    MAT_CRUISER,
                );
                // Subtle engine glow / red-alert bridge scar beacon
                let fc = fleet_fac.color();
                let engine_pos = c_pos - c_rot.forward() * (205.0 * c_scale);
                push_inst(
                    &mut snap.additive,
                    MeshId::ExplosionSphere,
                    engine_pos,
                    c_rot,
                    [10.0 * c_scale, 7.0 * c_scale, 18.0 * c_scale],
                    [fc[0], fc[1], fc[2], 0.85],
                    [0.0, 1.0, 3.0, 3.0],
                );
                if (is_player_flag || is_enemy_flag) && snap.lights.len() < HUB_MAX_LIGHTS_BUDGET {
                    let scar_red = is_player_flag
                        && (campaign.player_flagship.offline_sub_mask & SUB_BRIDGE) != 0;
                    let lcol = if scar_red {
                        [1.0, 0.25, 0.14]
                    } else {
                        [fc[0], fc[1], fc[2]]
                    };
                    snap.lights.push(PointLight::new(c_pos, 260.0, lcol, 3.2));
                }
                cruisers_emitted += 1;
            }

            // Pulsing Amber Distress Flare on active `defense_node`
            if campaign.defense_node == Some(i as u8) {
                let pulse = 0.65 + 0.35 * (time * 6.5).sin();
                let flare_pos = p.pos + Vec3::Y * (r + 16.0);
                push_inst(
                    &mut snap.additive,
                    MeshId::CommandPostBeacon,
                    flare_pos,
                    Quat::IDENTITY,
                    [1.6, 1.15 * pulse, 1.6],
                    [1.0, 0.62, 0.12, 0.78 * pulse],
                    [0.0, 1.0, 3.2 * pulse, 3.0],
                );
                push_inst(
                    &mut snap.additive,
                    MeshId::ExplosionSphere,
                    p.pos + Vec3::Y * (r + 48.0),
                    Quat::IDENTITY,
                    [18.0 + 6.0 * pulse; 3],
                    [1.0, 0.56, 0.10, 0.70 * pulse],
                    [0.0, 1.0, 3.8 * pulse, 3.0],
                );
                if snap.lights.len() < HUB_MAX_LIGHTS_BUDGET {
                    snap.lights.push(PointLight::new(
                        p.pos + Vec3::Y * (r + 42.0),
                        420.0,
                        [1.0, 0.58, 0.12],
                        4.0 * pulse,
                    ));
                }
            }

            // 1-2 Sunlit `CommandPostBeacon` Surface Pins + Glowing Orbital Drop Ring within ~600 m
            let surf_dist = (dist_sq.sqrt() - r).max(0.0);
            if (rank < 3 && surf_dist <= 900.0) || is_sel {
                let sc = (p.site_count as usize).min(2);
                let pin_col = if campaign.defense_node == Some(i as u8) {
                    [1.0, 0.66, 0.14, 0.75]
                } else {
                    [own_rgb[0], own_rgb[1], own_rgb[2], 0.72]
                };
                for si in 0..sc {
                    let spread = if sc == 1 {
                        0.0
                    } else if si == 0 {
                        -0.34
                    } else {
                        0.34
                    };
                    let surf_dir = (sun_dir
                        + Vec3::new(spread, 0.25 + (si as f32) * 0.18, -spread * 0.5))
                    .normalize();
                    let pin_pos = p.pos + surf_dir * (r * 0.99);
                    let pin_rot = Quat::from_rotation_arc(Vec3::Y, surf_dir);
                    push_inst(
                        &mut snap.additive,
                        MeshId::CommandPostBeacon,
                        pin_pos,
                        pin_rot,
                        [0.85, 0.32, 0.85],
                        pin_col,
                        [0.0, 1.0, 2.4, 3.0],
                    );
                }

                // Glowing Open Hexagonal Orbital Drop / Landing Ring when approaching within ~600 m
                if is_app && surf_dist <= HUB_APPROACH_RANGE_M && campaign.is_planet_landable(i) {
                    let to_ship = (self.ship_pos - p.pos).normalize_or_zero();
                    let ring_dir = if to_ship.length_squared() > 1e-4 {
                        to_ship
                    } else {
                        sun_dir
                    };
                    let ring_center = p.pos + ring_dir * (r + 58.0);
                    let ring_rot = Quat::from_rotation_arc(Vec3::Y, ring_dir);
                    let pulse = 0.82 + 0.18 * (time * 4.2).sin();
                    let ring_rgb = if campaign.defense_node == Some(i as u8) {
                        [1.0, 0.68, 0.14]
                    } else if campaign.is_planet_patrol_ready(i) {
                        [0.24, 0.96, 0.68]
                    } else {
                        [0.20, 0.90, 1.0]
                    };
                    let ring_r = 21.0f32;
                    for seg in 0..6 {
                        let a = (seg as f32) * (TAU / 6.0) + time * 0.45;
                        let local_p = Vec3::new(a.cos() * ring_r, 0.0, a.sin() * ring_r);
                        let seg_pos = ring_center + ring_rot.mul_vec3(local_p);
                        let seg_rot = ring_rot * Quat::from_rotation_y(-a);
                        push_inst(
                            &mut snap.additive,
                            MeshId::Cube,
                            seg_pos,
                            seg_rot,
                            [1.1, 1.3, 16.5],
                            [ring_rgb[0], ring_rgb[1], ring_rgb[2], 0.48 * pulse],
                            [0.0, 1.0, 2.0 * pulse, 3.0],
                        );
                    }
                }
            }

            // Attach PointLights ONLY to nearest 4-6 planets (capped strictly <= HUB_MAX_LIGHTS_BUDGET)
            if planet_lights_emitted < MAX_PLANET_LIGHTS
                && snap.lights.len() + 1 < HUB_MAX_LIGHTS_BUDGET
            {
                let lpos = p.pos + sun_dir * (r * 1.25);
                snap.lights.push(PointLight::new(lpos, r * 4.2, atm, 2.4));
                planet_lights_emitted += 1;
            }
        }

        // 4. Player Chase-Cam Starfighter + Twin Engine Plumes + Thruster PointLight
        let ship_rot = Quat::from_euler_yxz(self.ship_yaw, self.ship_pitch, self.ship_bank);
        let (ship_mesh, ship_tint, plume_col) = if campaign.player_faction == Faction::Dominion {
            (
                MeshId::DominionFighter,
                [0.68, 0.56, 0.58, 1.0],
                [1.0, 0.36, 0.16, 0.92],
            )
        } else {
            (
                MeshId::VanguardFighter,
                [0.86, 0.94, 1.0, 1.0],
                [0.24, 0.86, 1.0, 0.92],
            )
        };
        let hover_bob = (time * 2.8).sin() * 0.22;
        let render_ship_pos = self.ship_pos + Vec3::Y * hover_bob;
        push_inst(
            &mut snap.opaque,
            ship_mesh,
            render_ship_pos,
            ship_rot,
            [1.15, 1.15, 1.15],
            ship_tint,
            MAT_SHIP,
        );

        let fwd = ship_rot.forward();
        let right = ship_rot.right();
        let up = ship_rot.up();
        let boost_f = if self.boosting || self.in_slipstream || warp.active {
            1.0
        } else {
            0.0
        };
        let plume_len = lerp(0.36, 0.92, clamp(self.throttle + boost_f * 0.55, 0.0, 1.0));
        let plume_w = lerp(0.22, 0.34, boost_f);
        let plume_em = lerp(2.2, 4.4, boost_f) * (0.90 + 0.10 * (time * 24.0).sin());
        for &side in &[-1.62f32, 1.62f32] {
            let epos = render_ship_pos - fwd * (7.9 + plume_len * 2.8) + right * side - up * 0.12;
            push_inst(
                &mut snap.additive,
                MeshId::BlasterBolt,
                epos,
                ship_rot,
                [plume_w, plume_w, plume_len],
                plume_col,
                [0.0, 1.0, plume_em, 3.0],
            );
        }
        if snap.lights.len() < HUB_MAX_LIGHTS_BUDGET {
            snap.lights.push(PointLight::new(
                render_ship_pos - fwd * 12.0,
                32.0,
                [plume_col[0], plume_col[1], plume_col[2]],
                1.6 + boost_f * 1.4,
            ));
        }

        // Hard safety invariants
        debug_assert!(snap.lights.len() <= HUB_MAX_LIGHTS_BUDGET);
        debug_assert!(snap.opaque.len() + snap.additive.len() <= HUB_MAX_INSTANCES_BUDGET);
        snap
    }
}
