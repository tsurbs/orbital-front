//! 3D scene & entity render-instance emission: `build_snapshot`, grass pushers,
//! hover tanks, troopers, starfighters, capital cruisers, turrets, interior cores, and blast doors.

use crate::math::{
    FRAC_PI_2, Mat4, Mat4Ext, PI, Quat, QuatExt, TAU, Vec2, Vec3, Vec3Swizzles, clamp, deg_to_rad,
    lerp, smoothstep,
};
use crate::types::{
    Faction, GamePhase, InfantryClass, MeshId, PointLight, RenderInstance, SceneSnapshot,
    TelemetrySnapshot,
};
use crate::world::{
    CapitalShip, EXTERIOR_TURRET_COUNT, ExteriorTurretKind, HoverTank, PLANET_CENTER,
    PLANET_RADIUS, PilotKind, ProjectileKind, Trooper,
};

use super::camera::CameraOverride;
use super::{Simulation, cruiser_ops, shields, vehicle_specs};

#[inline]
pub(super) fn wrap_angle_rad(mut a: f32) -> f32 {
    while a > PI {
        a -= TAU;
    }
    while a < -PI {
        a += TAU;
    }
    a
}

/// Smoothly aligns a trooper's lower-body `legs_yaw` toward horizontal movement direction
/// (clamped within `+-0.95 rad` of upper-body `yaw`) and returns to `yaw` when stationary.
#[inline(never)]
pub(super) fn update_trooper_legs_yaw(t: &mut Trooper, dt: f32) {
    let horiz = Vec2::new(t.velocity.x, t.velocity.z);
    let desired = if horiz.length_squared() > 0.25 {
        let move_yaw = (-horiz.x).atan2(-horiz.y);
        let rel = wrap_angle_rad(move_yaw - t.yaw);
        let clamped_rel = if rel.abs() > 2.0 {
            clamp(wrap_angle_rad(rel + PI), -0.85, 0.85)
        } else {
            clamp(rel, -0.95, 0.95)
        };
        t.yaw + clamped_rel
    } else {
        t.yaw
    };
    let diff = wrap_angle_rad(desired - t.legs_yaw);
    t.legs_yaw = wrap_angle_rad(t.legs_yaw + diff * clamp(dt * 11.0, 0.0, 1.0));
}

#[inline(never)]
fn apply_hit_flash(base: [f32; 4], flash: f32) -> [f32; 4] {
    if flash <= 0.001 {
        return base;
    }
    let t = clamp(flash * 3.0, 0.0, 0.85);
    [
        lerp(base[0], 1.0, t),
        lerp(base[1], 0.92, t),
        lerp(base[2], 0.82, t),
        base[3],
    ]
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn push_inst(
    dst: &mut Vec<RenderInstance>,
    mesh: MeshId,
    pos: &Vec3,
    rot: &Quat,
    scale: &[f32; 3],
    color: &[f32; 4],
    mat: &[f32; 4],
    shadow: bool,
) {
    dst.push(RenderInstance::new(
        mesh,
        Mat4::from_scale_rotation_translation(Vec3::from_array(*scale), *rot, *pos),
        *color,
        *mat,
        shadow,
    ));
}

/// Maintains up to 32 highest-priority (lowest weighted distance^2) point lights in-place
/// without instantiating `slice::sort_by` (~3.6 KiB code-size savings + zero scratch allocation).
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn push_light(
    dst: &mut Vec<PointLight>,
    scores: &mut [f32; 32],
    eye: &Vec3,
    pos: &Vec3,
    radius: f32,
    col: &[f32; 4],
    intensity: f32,
    weight: f32,
) {
    let score = pos.distance_squared(*eye) * weight;
    let light = PointLight::new(*pos, radius, [col[0], col[1], col[2]], intensity);
    let len = dst.len();
    if len < 32 {
        scores[len] = score;
        dst.push(light);
    } else {
        let mut worst = 0usize;
        for (i, &s) in scores.iter().enumerate().skip(1) {
            if s > scores[worst] {
                worst = i;
            }
        }
        if score < scores[worst] {
            scores[worst] = score;
            dst[worst] = light;
        }
    }
}

/// Zero-overhead helper binding destination buffers & camera eye for concise instance/light emission.
struct SceneEmitter<'a> {
    opaque: &'a mut Vec<RenderInstance>,
    additive: &'a mut Vec<RenderInstance>,
    lights: &'a mut Vec<PointLight>,
    scores: &'a mut [f32; 32],
    eye: Vec3,
}

impl<'a> SceneEmitter<'a> {
    #[inline(never)]
    fn op(&mut self, m: MeshId, p: &Vec3, r: &Quat, s: &[f32; 3], c: &[f32; 4], mat: &[f32; 4]) {
        push_inst(self.opaque, m, p, r, s, c, mat, false);
    }
    #[inline(never)]
    fn op_s(&mut self, m: MeshId, p: &Vec3, r: &Quat, s: &[f32; 3], c: &[f32; 4], mat: &[f32; 4]) {
        push_inst(self.opaque, m, p, r, s, c, mat, true);
    }
    #[inline(never)]
    fn add(&mut self, m: MeshId, p: &Vec3, r: &Quat, s: &[f32; 3], c: &[f32; 4], mat: &[f32; 4]) {
        push_inst(self.additive, m, p, r, s, c, mat, false);
    }
    #[inline(never)]
    fn light(&mut self, p: &Vec3, rad: f32, col: &[f32; 4], int: f32, wt: f32) {
        push_light(self.lights, self.scores, &self.eye, p, rad, col, int, wt);
    }
    #[inline(never)]
    fn light_pt(&mut self, l: &PointLight, wt: f32) {
        let lp = Vec3::new(l.pos_radius[0], l.pos_radius[1], l.pos_radius[2]);
        self.light(
            &lp,
            l.pos_radius[3],
            &l.color_intensity,
            l.color_intensity[3],
            wt,
        );
    }
}

#[inline(never)]
fn emit_culled_opaque(
    visuals: &[RenderInstance],
    meta: &[crate::world::foliage::VisualCullMeta],
    eye: Vec3,
    elevated: bool,
    opaque: &mut Vec<RenderInstance>,
) {
    for (inst, m) in visuals.iter().zip(meta.iter()) {
        let d2 = (m.center - eye).length_squared();
        let max_d2 = if elevated {
            m.overview_cull_sq
        } else {
            m.cull_dist_sq
        };
        if d2 <= max_d2 {
            let mut out = *inst;
            out.cast_shadow = out.cast_shadow && d2 <= m.shadow_dist_sq;
            opaque.push(out);
        }
    }
}

impl Simulation {
    fn collect_grass_pushers(&self, cam_eye: Vec3) -> [[f32; 4]; 4] {
        let mut out = [[0.0f32; 4]; 4];
        if self.world.arch.is_indoor_base || cam_eye.y > crate::render::grass::GRASS_MAX_ALTITUDE {
            return out;
        }
        let mut count = 0usize;
        let player = self.world.player();
        if player.alive {
            if let Some(tid) = player.in_tank_id {
                if let Some(tank) = self.world.tank_by_id(tid) {
                    out[count] = [tank.position.x, tank.position.y, tank.position.z, 3.6];
                    count += 1;
                }
            } else if player.in_ship_id.is_none() {
                out[count] = [
                    player.position.x,
                    player.position.y,
                    player.position.z,
                    1.65,
                ];
                count += 1;
            }
        }
        // Up to 3 closest alive hover tanks within 90 m of the camera
        let mut best_d2 = [90.0f32 * 90.0; 4];
        for tank in &self.world.hover_tanks {
            if !tank.alive || player.in_tank_id == Some(tank.id) {
                continue;
            }
            let d2 = tank.position.distance_squared(cam_eye);
            if d2 >= 90.0 * 90.0 {
                continue;
            }
            if count < 4 {
                out[count] = [tank.position.x, tank.position.y, tank.position.z, 3.6];
                best_d2[count] = d2;
                count += 1;
            } else {
                let mut worst_i = 1usize;
                for i in 2..4 {
                    if best_d2[i] > best_d2[worst_i] {
                        worst_i = i;
                    }
                }
                if d2 < best_d2[worst_i] {
                    out[worst_i] = [tank.position.x, tank.position.y, tank.position.z, 3.6];
                    best_d2[worst_i] = d2;
                }
            }
        }
        out
    }

    pub fn build_snapshot(&self, telemetry: &TelemetrySnapshot, aspect: f32) -> SceneSnapshot {
        self.build_snapshot_with_override(telemetry, aspect, None)
    }

    pub(crate) fn build_snapshot_with_override(
        &self,
        telemetry: &TelemetrySnapshot,
        aspect: f32,
        cam_override: Option<&CameraOverride>,
    ) -> SceneSnapshot {
        let aspect = aspect.max(0.1);

        // Lightweight 3D Free-Roam Sector Flight Hub: emit directly from CampaignHubState without
        // touching World, terrain, foliage, or grass (PRD 069 Section 5.1).
        if self.game_phase == GamePhase::Campaign
            && self.campaign.active
            && !self.campaign_ui.entry_open
            && cam_override.is_none()
        {
            let mut snap = self.campaign_ui.hub.build_hub_snapshot(
                &self.campaign,
                self.campaign_ui.selected_node,
                self.time,
            );
            let view = Mat4::look_at_rh(snap.camera_eye, snap.camera_target, snap.camera_up);
            let proj =
                Mat4::perspective_rev_z(deg_to_rad(snap.camera_fov_deg), aspect, 0.25, 45_000.0);
            let view_proj = proj * view;
            self.populate_hud(&mut snap, &view_proj, telemetry);
            return snap;
        }

        let cam = cam_override
            .copied()
            .unwrap_or_else(|| self.compute_active_camera());
        let eye = cam.eye;

        let mut snap = SceneSnapshot {
            camera_eye: cam.eye,
            camera_target: cam.target,
            camera_up: cam.up,
            camera_fov_deg: cam.fov_deg,
            camera_altitude: cam.eye.y,
            sun_dir: self.world.map.sun_dir,
            sun_color: self.world.map.sun_color,
            biome_uniforms: self.world.map.biome_uniforms(),
            weather_params: if self.world.arch.is_indoors(cam.eye) {
                [0.0; 4]
            } else {
                self.world.weather.shader_params(cam.eye.y)
            },
            wind_params: [
                self.world.weather.wind_dir.x,
                self.world.weather.wind_dir.y,
                self.world.weather.wind_speed,
                crate::render::grass::GRASS_FADE_END,
            ],
            grass_pushers: self.collect_grass_pushers(cam.eye),
            opaque: Vec::with_capacity(
                760 + self.world.arch.visuals.len()
                    + self.world.city_skyline.len()
                    + self.world.natural_visuals.len().min(960)
                    + self.world.dressing.visuals.len().min(480),
            ),
            additive: Vec::with_capacity(240),
            lights: Vec::with_capacity(32),
            time: self.time,
            reentry_intensity: cam.reentry_intensity,
            damage_flash: cam.damage_flash,
            speed_factor: cam.speed_factor,
            ..SceneSnapshot::default()
        };

        const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
        const ONE3: [f32; 3] = [1.0, 1.0, 1.0];
        const MAT_TERRAIN: [f32; 4] = [0.04, 0.90, 0.0, 1.0];
        const MAT_PLANET: [f32; 4] = [0.05, 0.86, 0.0, 6.0];
        const MAT_CP: [f32; 4] = [0.48, 0.40, 0.0, 2.0];
        const MAT_PAD: [f32; 4] = [0.42, 0.48, 0.0, 2.0];
        const MAT_CLOUD: [f32; 4] = [0.0, 0.95, 0.12, 5.0];
        const MAT_CRUISER: [f32; 4] = [0.65, 0.36, 0.0, 4.0];
        const MAT_ROCK: [f32; 4] = [0.08, 0.88, 0.0, 13.0];
        const MAT_SHIP: [f32; 4] = [0.66, 0.26, 0.0, 15.0];
        const PAD_TINTS: [[f32; 4]; 3] = [
            [0.76, 0.84, 0.94, 1.0],
            [0.72, 0.64, 0.66, 1.0],
            [0.80, 0.78, 0.74, 1.0],
        ];
        const CRUISER_TINTS: [[f32; 4]; 3] = [
            [0.88, 0.92, 0.98, 1.0],
            [0.64, 0.58, 0.62, 1.0],
            [0.80, 0.80, 0.82, 1.0],
        ];
        const SHIP_TINTS: [[f32; 4]; 3] = [
            [0.84, 0.92, 1.0, 1.0],
            [0.66, 0.54, 0.56, 1.0],
            [0.84, 0.84, 0.86, 1.0],
        ];

        let mut light_scores = [0.0f32; 32];
        let mut em = SceneEmitter {
            opaque: &mut snap.opaque,
            additive: &mut snap.additive,
            lights: &mut snap.lights,
            scores: &mut light_scores,
            eye,
        };

        // 1. Sculpted Ground Battlefield Terrain + Outdoor Liquid Plane + Curved Planetary Sphere
        em.op_s(
            MeshId::Terrain,
            &Vec3::ZERO,
            &Quat::IDENTITY,
            &ONE3,
            &WHITE,
            &MAT_TERRAIN,
        );
        if !self.world.arch.is_indoor_base
            && let Some(liq_y) = self.world.map.liquid_level
            && self.world.map.liquid_kind != crate::terrain_math::LiquidKind::None
        {
            let shimmer = 0.5 + 0.5 * (self.time * 2.2).sin();
            let (col, mat) = match self.world.map.liquid_kind {
                crate::terrain_math::LiquidKind::Water => (
                    [0.09, 0.38 + shimmer * 0.02, 0.54 + shimmer * 0.02, 1.0],
                    [0.08, 0.08, 0.0, 8.0],
                ),
                crate::terrain_math::LiquidKind::IceWater => (
                    [0.44, 0.70 + shimmer * 0.02, 0.86, 1.0],
                    [0.10, 0.14, 0.0, 9.0],
                ),
                crate::terrain_math::LiquidKind::Lava => (
                    [1.0, 0.30 + shimmer * 0.05, 0.04, 1.0],
                    [0.08, 0.42, 0.0, 10.0],
                ),
                crate::terrain_math::LiquidKind::None => ([0.0; 4], [0.0; 4]),
            };
            let lp = Vec3::new(0.0, liq_y - 0.15, 0.0);
            em.op(
                MeshId::Cube,
                &lp,
                &Quat::IDENTITY,
                &[2280.0, 0.30, 2280.0],
                &col,
                &mat,
            );
            if self.world.map.liquid_kind == crate::terrain_math::LiquidKind::Lava {
                let gp = Vec3::new(cam.target.x, liq_y + 12.0, cam.target.z);
                em.light(
                    &gp,
                    160.0,
                    &[1.0, 0.34, 0.06, 1.0],
                    3.0 + shimmer * 0.8,
                    1.2,
                );
            }
        }
        em.op(
            MeshId::PlanetSphere,
            &PLANET_CENTER,
            &Quat::IDENTITY,
            &[PLANET_RADIUS; 3],
            &WHITE,
            &MAT_PLANET,
        );

        // 3. Command Posts + Tall Pulsing Skybeams
        let beacon_scale = if self.world.arch.is_indoor_base {
            [0.42, 0.14, 0.42]
        } else {
            [0.58, 1.45, 0.58]
        };
        for cp in &self.world.command_posts {
            let color = cp.owner.color();
            em.op_s(
                MeshId::CommandPostBase,
                &cp.position,
                &Quat::IDENTITY,
                &ONE3,
                &color,
                &MAT_CP,
            );
            let pulse = if cp.contested {
                0.75 + 0.35 * (self.time * 8.0).sin()
            } else {
                0.92 + 0.08 * (self.time * 2.5 + cp.spec.id as f32).sin()
            };
            let bc = [color[0], color[1], color[2], 0.64 * pulse];
            em.add(
                MeshId::CommandPostBeacon,
                &cp.position,
                &Quat::IDENTITY,
                &beacon_scale,
                &bc,
                &[0.0, 1.0, 2.15 * pulse, 3.0],
            );
            em.light(
                &(cp.position + Vec3::new(0.0, 14.0, 0.0)),
                65.0,
                &color,
                2.2 * pulse,
                1.0,
            );
        }

        // 4. Starfighter Landing Pads & 5. Tactical Fortifications
        for pad in &self.world.landing_pads {
            let owner = self.world.command_posts[pad.spec.owner_cp].owner;
            let rot = Quat::from_rotation_y(pad.yaw);
            em.op_s(
                MeshId::LandingPad,
                &pad.position,
                &rot,
                &ONE3,
                &PAD_TINTS[owner as usize],
                &MAT_PAD,
            );
        }
        for prop in &self.world.structures {
            em.op_s(
                prop.mesh,
                &prop.position,
                &prop.rotation,
                &prop.scale.to_array(),
                &prop.color,
                &prop.material,
            );
        }

        // 5b. Procedural Architecture, City Skyline, Distance-Culled Foliage/Rocks/Dressing, Blast Doors & Lights
        em.opaque.extend_from_slice(&self.world.arch.visuals);
        self.world.emit_city_skyline(em.opaque);
        if eye.y <= 1400.0 {
            let elevated = eye.y > 90.0;
            emit_culled_opaque(
                &self.world.natural_visuals,
                &self.world.natural_visual_meta,
                eye,
                elevated,
                em.opaque,
            );
            emit_culled_opaque(
                &self.world.dressing.visuals,
                &self.world.dressing.visual_meta,
                eye,
                elevated,
                em.opaque,
            );
            for (inst, meta) in self
                .world
                .dressing
                .additive_visuals
                .iter()
                .zip(self.world.dressing.additive_meta.iter())
            {
                let max_d2 = if elevated {
                    meta.overview_cull_sq
                } else {
                    meta.cull_dist_sq
                };
                if (meta.center - eye).length_squared() <= max_d2 {
                    em.additive.push(*inst);
                }
            }
            for light in &self.world.dressing.lights {
                let lp = Vec3::new(
                    light.pos_radius[0],
                    light.pos_radius[1],
                    light.pos_radius[2],
                );
                if (lp - eye).length_squared() <= 260.0 * 260.0 {
                    em.light_pt(light, 0.95);
                }
            }
        }
        emit_blast_door_and_hangar_visuals(&self.world.arch, self.time, em.opaque, em.additive);
        for light in &self.world.arch.lights {
            em.light_pt(light, 1.15);
        }

        // 6. Volumetric Cloud Deck & Indoor-Aware Weather Particles + Sky Lightning
        let (ctint, _) = self.world.weather.cloud_tint_and_drift();
        for cloud in &self.world.clouds {
            let col = [
                cloud.color[0] * ctint[0],
                cloud.color[1] * ctint[1],
                cloud.color[2] * ctint[2],
                cloud.color[3],
            ];
            em.add(
                MeshId::CloudPuff,
                &cloud.position,
                &cloud.rotation,
                &cloud.scale.to_array(),
                &col,
                &MAT_CLOUD,
            );
        }
        let cam_fwd = (cam.target - eye).normalize_or_zero();
        let mut lightning_bolts: Vec<RenderInstance> = Vec::new();
        if let Some(llight) = self.world.weather.emit_particles(
            &self.world.arch,
            eye,
            cam_fwd,
            self.time,
            em.additive,
            &mut lightning_bolts,
        ) {
            em.light_pt(&llight, 2.5);
        }
        em.additive.extend_from_slice(&lightning_bolts);

        // 7. Orbital Capital Cruisers, Destructible Subsystems, Shield Domes, Interiors, Turrets & Plumes
        let patrol_pf = self.world.player().faction;
        for ship in &self.world.capital_ships {
            if self.campaign_patrol && ship.faction != patrol_pf {
                continue;
            }
            em.op(
                MeshId::CapitalCruiserHull,
                &ship.position,
                &ship.rotation,
                &ONE3,
                &CRUISER_TINTS[ship.faction as usize],
                &MAT_CRUISER,
            );
            let fc = ship.faction.color();
            em.light(&ship.hangar_center_world(), 160.0, &fc, 5.5, 1.0);

            for (si, sub) in ship.subsystems.iter().enumerate() {
                let spos = ship.subsystem_world_pos(si);
                let (color, emissive) = if sub.destroyed {
                    ([0.18, 0.16, 0.16, 1.0], 0.0)
                } else {
                    let pulse = 1.0 + 0.25 * (self.time * 4.0 + si as f32).sin();
                    let hf = sub.hit_flash * 2.5;
                    (
                        [
                            lerp(fc[0], 1.0, hf),
                            lerp(fc[1], 1.0, hf),
                            lerp(fc[2], 1.0, hf),
                            1.0,
                        ],
                        1.4 * pulse + sub.hit_flash * 4.0,
                    )
                };
                em.op(
                    MeshId::CapitalSubsystem,
                    &spos,
                    &ship.rotation,
                    &sub.scale.to_array(),
                    &color,
                    &[0.55, 0.34, emissive, 2.0],
                );
                if !sub.destroyed {
                    em.light(&spos, 120.0, &fc, 4.0, 1.0);
                }
            }

            if ship.shield_generator_alive() && ship.shield > 0.0 {
                let sc = [fc[0], fc[1], fc[2], 0.10 + ship.shield_flash * 0.24];
                let sm = [0.0, 0.2, 1.15 + ship.shield_flash * 2.4, 3.0];
                em.add(
                    MeshId::ShieldDome,
                    &ship.position,
                    &ship.rotation,
                    &[115.0, 70.0, 235.0],
                    &sc,
                    &sm,
                );
            }

            emit_cruiser_interior_instances(
                ship,
                self.time,
                &eye,
                em.opaque,
                em.additive,
                em.lights,
                em.scores,
            );
            emit_cruiser_turret_instances(
                ship,
                self.time,
                &eye,
                em.opaque,
                em.additive,
                em.lights,
                em.scores,
            );
            emit_cruiser_engine_plumes(
                ship,
                self.time,
                &eye,
                em.opaque,
                em.additive,
                em.lights,
                em.scores,
            );
        }

        // 8. Orbiting Asteroids & 9. Hover Tanks
        for rock in &self.world.asteroids {
            em.op(
                MeshId::Asteroid,
                &rock.position,
                &rock.rotation,
                &rock.scale.to_array(),
                &rock.color,
                &MAT_ROCK,
            );
        }
        for tank in &self.world.hover_tanks {
            if !tank.alive
                || (tank.pilot == PilotKind::Player && self.first_person && cam_override.is_none())
            {
                continue;
            }
            emit_hover_tank_instances(
                tank,
                self.time,
                &eye,
                em.opaque,
                em.additive,
                em.lights,
                em.scores,
            );
        }

        // 10. Starfighters + Engine Exhausts + VTOL Hover Bob + Wingtip Flashes
        for ship in &self.world.starfighters {
            if !ship.alive
                || (ship.pilot == PilotKind::Player && self.first_person && cam_override.is_none())
            {
                continue;
            }
            let hover_bob = if ship.pilot != PilotKind::Parked
                && ship.speed < 35.0
                && (ship.position.y < 320.0 || ship.position.y > 3200.0)
            {
                (self.time * 3.0 + ship.id as f32).sin() * 0.18
            } else {
                0.0
            };
            let render_pos = ship.position + Vec3::new(0.0, hover_bob, 0.0);
            let fspec = vehicle_specs::fighter_class_spec(ship.class);
            let col = apply_hit_flash(SHIP_TINTS[ship.chassis_faction as usize], ship.hit_flash);
            if ship.position.y < 850.0 {
                em.op_s(
                    ship.mesh_id(),
                    &render_pos,
                    &ship.rotation,
                    &fspec.hull_scale,
                    &col,
                    &MAT_SHIP,
                );
            } else {
                em.op(
                    ship.mesh_id(),
                    &render_pos,
                    &ship.rotation,
                    &fspec.hull_scale,
                    &col,
                    &MAT_SHIP,
                );
            }
            if eye.distance_squared(render_pos) < 420.0 * 420.0 {
                vehicle_specs::emit_fighter_class_attachments(
                    ship,
                    render_pos,
                    self.time,
                    em.opaque,
                    em.additive,
                );
            }

            if ship.pilot != PilotKind::Parked {
                let fwd = ship.rotation.forward();
                let right = ship.rotation.right();
                let up = ship.rotation.up();
                let (plume_w, plume_len, emissive) =
                    vehicle_specs::fighter_plume_params(ship, self.time);
                let glow_color = if ship.faction == Faction::Vanguard {
                    [0.24, 0.84, 1.0, 0.88]
                } else {
                    [1.0, 0.34, 0.16, 0.88]
                };
                let emat = [0.0, 1.0, emissive, 3.0];
                let escale = [plume_w, plume_w, plume_len];
                for &side in &[-1.42f32 * fspec.hull_scale[0], 1.42 * fspec.hull_scale[0]] {
                    let epos = render_pos - fwd * (6.9 * fspec.hull_scale[2] + plume_len * 2.8)
                        + right * side
                        - up * 0.12;
                    em.add(
                        MeshId::BlasterBolt,
                        &epos,
                        &ship.rotation,
                        &escale,
                        &glow_color,
                        &emat,
                    );
                }
                if ship.muzzle_flash_timer > 0.0 {
                    let ff = clamp(ship.muzzle_flash_timer / 0.055, 0.0, 1.0);
                    let fs = 0.65 + 0.35 * ff;
                    let fscale = [0.34 * fs, 0.34 * fs, 0.92 * fs];
                    let fmat = [0.0, 1.0, 4.4 * ff, 3.0];
                    let (wx, wy, wz) = if ship.chassis_faction == Faction::Vanguard {
                        (
                            5.46f32 * fspec.hull_scale[0],
                            1.48f32 * fspec.hull_scale[1],
                            2.42f32 * fspec.hull_scale[2],
                        )
                    } else {
                        (
                            3.72 * fspec.hull_scale[0],
                            2.24 * fspec.hull_scale[1],
                            6.10 * fspec.hull_scale[2],
                        )
                    };
                    for &sx in &[-wx, wx] {
                        for &sy in &[-wy, wy] {
                            let fpos = render_pos + right * sx + up * sy + fwd * wz;
                            em.add(
                                MeshId::ExplosionSphere,
                                &fpos,
                                &ship.rotation,
                                &fscale,
                                &glow_color,
                                &fmat,
                            );
                        }
                    }
                }
                if ship.pilot == PilotKind::Player {
                    em.light(
                        &(render_pos - fwd * 12.0),
                        18.0,
                        &glow_color,
                        if ship.boosting { 1.8 } else { 1.0 },
                        1.0,
                    );
                }
            }
        }

        // 11. Articulated Infantry Troopers + 11b. Remote Multiplayer Entities
        for t in &self.world.troopers {
            if !t.alive || t.in_vehicle() {
                continue;
            }
            let scoped_hide_self = t.class == InfantryClass::Marksman && self.ads_factor > 0.55;
            if t.is_player && (self.first_person || scoped_hide_self) && cam_override.is_none() {
                continue;
            }
            emit_trooper_instances(t, self.time, em.opaque, em.additive);
        }
        self.mp.emit_remote_instances(
            self.time,
            &eye,
            em.opaque,
            em.additive,
            em.lights,
            em.scores,
        );

        // 12. Active Glowing Projectiles & 13. Expanding HDR Explosions & 13b. Dome Shields
        for proj in &self.world.projectiles {
            let rot = Quat::looking_to(proj.velocity.normalize_or_zero(), Vec3::Y);
            let is_mortar = proj.is_arc_mortar();
            let (emissive, radius) = match proj.kind {
                ProjectileKind::Turbolaser => (5.0, 85.0),
                ProjectileKind::ProtonTorpedo => (4.4, 42.0),
                ProjectileKind::FighterLaser => (4.6, 18.0),
                ProjectileKind::Missile | ProjectileKind::TankShell => (4.6, 32.0),
                ProjectileKind::WeaponShot { tier, .. } if is_mortar || tier >= 2 => (5.2, 24.0),
                _ => (4.2, 18.0),
            };
            let mesh = if is_mortar {
                MeshId::ExplosionSphere
            } else {
                MeshId::BlasterBolt
            };
            em.add(
                mesh,
                &proj.position,
                &rot,
                &proj.scale.to_array(),
                &proj.color,
                &[0.0, 1.0, emissive, 3.0],
            );
            if proj.kind == ProjectileKind::ProtonTorpedo {
                em.add(
                    MeshId::ExplosionSphere,
                    &proj.position,
                    &rot,
                    &[1.25; 3],
                    &[0.24, 0.88, 1.0, 0.48],
                    &[0.0, 1.0, 2.8, 3.0],
                );
            }
            em.light(&proj.position, radius, &proj.color, 3.2, 1.0);
        }
        for exp in &self.world.explosions {
            let t = clamp(exp.age / exp.duration.max(0.01), 0.0, 1.0);
            let scale = exp.max_radius * (0.28 + 0.72 * t.sqrt());
            let fade = (1.0 - t) * (1.0 - t);
            let ec = [exp.color[0], exp.color[1], exp.color[2], fade];
            em.add(
                MeshId::ExplosionSphere,
                &exp.position,
                &Quat::IDENTITY,
                &[scale; 3],
                &ec,
                &[0.0, 1.0, 4.8 * fade, 3.0],
            );
            em.light(
                &exp.position,
                exp.max_radius * 4.5,
                &exp.color,
                exp.light_intensity * fade,
                0.25,
            );
        }
        shields::emit_dome_shield_instances(
            &self.world.dome_shields,
            self.time,
            em.opaque,
            em.additive,
        );

        // 14. Apply active post-swap warp-dive descent FOV/streaks/reentry fade & build HudState
        if self.campaign.warp.active {
            snap.camera_fov_deg = self.campaign.warp.fov_deg(snap.camera_fov_deg);
            snap.speed_factor = snap.speed_factor.max(self.campaign.warp.speed_factor());
            snap.reentry_intensity = snap
                .reentry_intensity
                .max(self.campaign.warp.reentry_intensity());
        }
        let view = Mat4::look_at_rh(snap.camera_eye, snap.camera_target, snap.camera_up);
        let proj = Mat4::perspective_rev_z(deg_to_rad(snap.camera_fov_deg), aspect, 0.25, 45_000.0);
        let view_proj = proj * view;
        self.populate_hud(&mut snap, &view_proj, telemetry);
        snap
    }
}

/// Emits distance-gated (`< 1800 m`) procedural 3D hull-mounted exterior auto-turrets for a
/// Capital Cruiser (PRD 037): armored pedestal, rotating twin-barrel turret housing oriented
/// along live `aim_dir`, glowing barrel tips, muzzle flash flares, offline droop, and charred wreckage.
#[inline(never)]
pub(super) fn emit_cruiser_turret_instances(
    ship: &CapitalShip,
    time: f32,
    eye: &Vec3,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
    lights: &mut Vec<PointLight>,
    light_scores: &mut [f32; 32],
) {
    if ship.position.distance_squared(*eye) > 1800.0 * 1800.0 {
        return;
    }
    const MAT_ARMOR: [f32; 4] = [0.68, 0.36, 0.0, 2.0];
    const MAT_BARREL: [f32; 4] = [0.82, 0.28, 0.0, 2.0];
    const MAT_CHARRED: [f32; 4] = [0.22, 0.85, 0.0, 0.0];
    const CHARRED_COL: [f32; 4] = [0.14, 0.13, 0.14, 1.0];
    const BARREL_COL: [f32; 4] = [0.24, 0.27, 0.32, 1.0];
    const OFFLINE_COL: [f32; 4] = [0.20, 0.22, 0.26, 1.0];

    let mut em = SceneEmitter {
        opaque,
        additive,
        lights,
        scores: light_scores,
        eye: *eye,
    };
    let powered = ship.turrets_powered();
    let fc = ship.faction.color();
    let (ped_tint, hull_tint) = if ship.faction == Faction::Vanguard {
        ([0.24, 0.28, 0.34, 1.0], [0.58, 0.66, 0.76, 1.0])
    } else {
        ([0.20, 0.21, 0.25, 1.0], [0.48, 0.44, 0.48, 1.0])
    };
    let cyl_align = Quat::from_rotation_x(-FRAC_PI_2);

    for ti in 0..EXTERIOR_TURRET_COUNT {
        let t = &ship.turrets[ti];
        let base_pos = ship.turret_world_pos(ti);
        let normal = ship.turret_world_normal(ti);
        let base_rot = Quat::from_rotation_arc(Vec3::Y, normal);
        let is_heavy = t.kind == ExteriorTurretKind::HeavyTurbolaser;

        let (ped_d, ped_h, piv_h, body_sz, bar_d, bar_len, bar_sep, tip_d, flash_r) = if is_heavy {
            (
                10.2f32,
                3.2f32,
                3.3f32,
                [6.6f32, 3.6, 7.8],
                1.28f32,
                9.2f32,
                1.75f32,
                1.52f32,
                3.2f32,
            )
        } else {
            (6.8, 2.4, 2.35, [4.5, 2.5, 5.2], 0.82, 6.2, 1.02, 1.02, 2.0)
        };

        let ped_col = if t.destroyed { CHARRED_COL } else { ped_tint };
        let ped_mat = if t.destroyed { MAT_CHARRED } else { MAT_ARMOR };
        em.op(
            MeshId::Cylinder,
            &(base_pos + normal * (ped_h * 0.28)),
            &base_rot,
            &[ped_d, ped_h, ped_d],
            &ped_col,
            &ped_mat,
        );

        if t.destroyed {
            let stump_sz = [body_sz[0] * 0.72, body_sz[1] * 0.55, body_sz[2] * 0.68];
            em.op(
                MeshId::Cube,
                &(base_pos + normal * (piv_h * 0.65)),
                &base_rot,
                &stump_sz,
                &CHARRED_COL,
                &MAT_CHARRED,
            );
            if (time * 5.2 + ti as f32 * 1.3).sin() > 0.15 {
                let er = if is_heavy { 1.4 } else { 1.0 };
                em.add(
                    MeshId::ExplosionSphere,
                    &(base_pos + normal * (piv_h * 0.95)),
                    &base_rot,
                    &[er; 3],
                    &[1.0, 0.34, 0.10, 0.85],
                    &[0.0, 1.0, 2.6, 3.0],
                );
            }
            continue;
        }

        let aim = t.aim_dir.normalize_or_zero();
        let aim_rot = Quat::looking_to(aim, normal);
        let barrel_rot = aim_rot * cyl_align;
        let right = aim_rot.right();
        let pivot = base_pos + normal * piv_h;

        let hf = clamp(t.hit_flash * 3.0, 0.0, 1.0);
        let body_col = if !powered {
            OFFLINE_COL
        } else {
            [
                lerp(hull_tint[0], 1.0, hf),
                lerp(hull_tint[1], 1.0, hf),
                lerp(hull_tint[2], 1.0, hf),
                1.0,
            ]
        };
        em.op(
            MeshId::Cube,
            &pivot,
            &aim_rot,
            &body_sz,
            &body_col,
            &[0.68, 0.34, hf * 2.5, 2.0],
        );

        let bar_fwd = body_sz[2] * 0.25 + bar_len * 0.5;
        let tip_fwd = bar_fwd + bar_len * 0.48;
        let tip_col = if powered {
            [fc[0], fc[1], fc[2], 1.0]
        } else {
            OFFLINE_COL
        };
        let tip_mat = if powered {
            [0.35, 0.25, 1.65 + t.muzzle_flash * 8.0, 3.0]
        } else {
            MAT_BARREL
        };

        for &side in &[-bar_sep, bar_sep] {
            em.op(
                MeshId::Cylinder,
                &(pivot + right * side + aim * bar_fwd),
                &barrel_rot,
                &[bar_d, bar_len, bar_d],
                &BARREL_COL,
                &MAT_BARREL,
            );
            em.op(
                MeshId::Cylinder,
                &(pivot + right * side + aim * tip_fwd),
                &barrel_rot,
                &[tip_d, 0.95, tip_d],
                &tip_col,
                &tip_mat,
            );
        }

        if powered && t.muzzle_flash > 0.0 {
            let flash_p = pivot + aim * (tip_fwd + 1.1);
            let f_scale = flash_r * clamp(t.muzzle_flash * 6.5, 0.45, 1.25);
            let f_col = [
                lerp(fc[0], 1.0, 0.55),
                lerp(fc[1], 1.0, 0.55),
                lerp(fc[2], 1.0, 0.55),
                0.92,
            ];
            em.add(
                MeshId::ExplosionSphere,
                &flash_p,
                &aim_rot,
                &[f_scale; 3],
                &f_col,
                &[0.0, 1.0, 4.2, 3.0],
            );
            em.light(
                &flash_p,
                if is_heavy { 52.0 } else { 34.0 },
                &f_col,
                if is_heavy { 3.6 } else { 2.2 },
                1.2,
            );
        }
    }
}

/// Emits distance-gated dynamic aft engine plumes (live glowing cones) or dark charred
/// dimming caps + sputtering ember sparks when `Engines` are destroyed (PRD 041).
#[inline(never)]
pub(super) fn emit_cruiser_engine_plumes(
    ship: &CapitalShip,
    time: f32,
    eye: &Vec3,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
    lights: &mut Vec<PointLight>,
    light_scores: &mut [f32; 32],
) {
    if ship.position.distance_squared(*eye) > 2400.0 * 2400.0 {
        return;
    }
    const BELLS: [([f32; 3], f32); 5] = [
        ([0.0, 0.0, 207.5], 13.5),
        ([-30.0, 0.0, 207.0], 12.2),
        ([30.0, 0.0, 207.0], 12.2),
        ([-53.0, 6.0, 203.8], 9.2),
        ([53.0, 6.0, 203.8], 9.2),
    ];
    const MAT_SHUTTER: [f32; 4] = [0.18, 0.88, 0.0, 0.0];
    const SHUTTER_COL: [f32; 4] = [0.06, 0.06, 0.07, 1.0];

    let mut em = SceneEmitter {
        opaque,
        additive,
        lights,
        scores: light_scores,
        eye: *eye,
    };
    let cyl_rot = ship.rotation * Quat::from_rotation_x(-FRAC_PI_2);
    let plume_int = cruiser_ops::engine_plume_intensity(ship, time);
    let fc = ship.faction.color();

    for (bi, &(lp, rad)) in BELLS.iter().enumerate() {
        if plume_int > 0.01 {
            let flick = plume_int * (0.92 + 0.10 * (time * 18.0 + bi as f32 * 1.7).sin());
            let cone_len = rad * 2.1 * flick;
            let cone_p = ship.local_to_world(Vec3::new(lp[0], lp[1], lp[2] + cone_len * 0.42));
            let col = [
                lerp(fc[0], 0.92, 0.42),
                lerp(fc[1], 0.96, 0.42),
                lerp(fc[2], 1.0, 0.42),
                0.38,
            ];
            em.add(
                MeshId::Cylinder,
                &cone_p,
                &cyl_rot,
                &[rad * 1.05, cone_len, rad * 1.05],
                &col,
                &[0.0, 1.0, 2.6 * flick, 3.0],
            );
            if bi == 0 {
                em.light(&cone_p, 175.0, &col, 3.8, 0.85);
            }
        } else {
            let d = rad * 2.05;
            em.op(
                MeshId::Cylinder,
                &ship.local_to_world(Vec3::from_array(lp)),
                &cyl_rot,
                &[d, 4.2, d],
                &SHUTTER_COL,
                &MAT_SHUTTER,
            );
            if (time * 9.5 + bi as f32 * 2.3).sin() > 0.62 {
                let er = rad * 0.45;
                let ep = ship.local_to_world(Vec3::new(lp[0], lp[1], lp[2] + 3.0));
                em.add(
                    MeshId::ExplosionSphere,
                    &ep,
                    &ship.rotation,
                    &[er; 3],
                    &[1.0, 0.34, 0.10, 0.55],
                    &[0.0, 1.0, 1.8, 3.0],
                );
            }
        }
    }
}

/// Emits procedural Capital Cruiser interior corridors, cover barriers, doorway frame beacons,
/// overhead lighting, and 4 distinct pulsing Internal Subsystem Cores when near the ship (`< 320m`).
#[inline(never)]
pub(super) fn emit_cruiser_interior_instances(
    ship: &CapitalShip,
    time: f32,
    eye: &Vec3,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
    lights: &mut Vec<PointLight>,
    light_scores: &mut [f32; 32],
) {
    if eye.distance_squared(ship.position) > 320.0 * 320.0 {
        return;
    }
    const MAT_FLOOR: [f32; 4] = [0.62, 0.28, 0.0, 14.0];
    const MAT_WALL: [f32; 4] = [0.48, 0.42, 0.0, 2.0];
    const MAT_COVER: [f32; 4] = [0.58, 0.34, 0.0, 15.0];
    const FLOOR_COL: [f32; 4] = [0.16, 0.19, 0.24, 1.0];
    const CEIL_COL: [f32; 4] = [0.13, 0.16, 0.20, 1.0];
    const WALL_COL: [f32; 4] = [0.24, 0.28, 0.34, 1.0];
    const COVER_COL: [f32; 4] = [0.30, 0.34, 0.40, 1.0];
    const CHARRED_COL: [f32; 4] = [0.14, 0.13, 0.13, 1.0];

    let mut em = SceneEmitter {
        opaque,
        additive,
        lights,
        scores: light_scores,
        eye: *eye,
    };
    let fc = ship.faction.color();
    let rot = ship.rotation;
    let (alert_col, alert_mul, red_alert) = cruiser_ops::interior_light_state(ship, time);

    // 1. Interior floor plates, ceiling slabs, and corridor/chamber walls
    for &(mn, mx) in &crate::physics::CRUISER_INTERIOR_WALLS[6..] {
        let (y0, y1, col, mat) = if mx[1] <= -15.4 {
            (-16.7f32, -15.5f32, FLOOR_COL, MAT_FLOOR)
        } else if mn[1] >= -7.6 {
            (-7.5f32, -6.5f32, CEIL_COL, MAT_WALL)
        } else {
            (mn[1], mx[1], WALL_COL, MAT_WALL)
        };
        let c = Vec3::new(
            (mn[0] + mx[0]) * 0.5,
            (y0 + y1) * 0.5,
            (mn[2] + mx[2]) * 0.5,
        );
        em.op(
            MeshId::Cube,
            &ship.local_to_world(c),
            &rot,
            &[mx[0] - mn[0], y1 - y0, mx[2] - mn[2]],
            &col,
            &mat,
        );
    }

    // 2. Waist-high tactical cover barriers + glowing trim strip
    let trim_mat = [0.0, 1.0, if red_alert { 2.4 * alert_mul } else { 1.8 }, 3.0];
    let trim_col = if red_alert {
        [alert_col[0], alert_col[1], alert_col[2], 0.90]
    } else {
        [fc[0], fc[1], fc[2], 0.85]
    };
    for &(mn, mx) in &crate::physics::CRUISER_INTERIOR_COVER {
        let c = Vec3::new(
            (mn[0] + mx[0]) * 0.5,
            (mn[1] + mx[1]) * 0.5,
            (mn[2] + mx[2]) * 0.5,
        );
        let size = [mx[0] - mn[0], mx[1] - mn[1], mx[2] - mn[2]];
        em.op(
            MeshId::Cube,
            &ship.local_to_world(c),
            &rot,
            &size,
            &COVER_COL,
            &MAT_COVER,
        );
        let tp = ship.local_to_world(Vec3::new(c.x, mx[1] + 0.06, c.z));
        em.add(
            MeshId::Cube,
            &tp,
            &rot,
            &[size[0] * 0.88, 0.12, 0.16],
            &trim_col,
            &trim_mat,
        );
    }

    // 3. Illuminated Doorway Frame Beacons + 3b. Shipboard Interior Props
    const DOOR_BEACONS: [([f32; 3], [f32; 3]); 8] = [
        ([-5.0, -12.0, -22.0], [0.35, 7.0, 0.45]),
        ([5.0, -12.0, -22.0], [0.35, 7.0, 0.45]),
        ([0.0, -8.5, -22.0], [10.4, 0.35, 0.45]),
        ([-5.0, -12.0, 66.0], [0.35, 7.0, 0.45]),
        ([5.0, -12.0, 66.0], [0.35, 7.0, 0.45]),
        ([0.0, -8.5, 66.0], [10.4, 0.35, 0.45]),
        ([-10.0, -8.5, -55.0], [0.45, 0.35, 10.2]),
        ([10.0, -8.5, -55.0], [0.45, 0.35, 10.2]),
    ];
    for &(lp, ls) in &DOOR_BEACONS {
        em.add(
            MeshId::Cube,
            &ship.local_to_world(Vec3::from_array(lp)),
            &rot,
            &ls,
            &trim_col,
            &[0.0, 1.0, 2.4, 3.0],
        );
    }
    type CruiserProp = (MeshId, [f32; 3], [f32; 3], f32, u8);
    const CRUISER_PROPS: [CruiserProp; 14] = [
        (
            MeshId::SupplyCrate,
            [-15.2, -15.5, 18.0],
            [1.6, 1.15, 1.2],
            0.1,
            0,
        ),
        (
            MeshId::SupplyCrate,
            [-15.2, -15.5, 20.0],
            [1.4, 1.0, 1.1],
            -0.12,
            0,
        ),
        (
            MeshId::FuelBarrel,
            [15.4, -15.5, 16.0],
            [1.05, 1.15, 1.05],
            0.0,
            1,
        ),
        (
            MeshId::FuelBarrel,
            [15.4, -15.5, 17.1],
            [1.05, 1.15, 1.05],
            0.4,
            1,
        ),
        (
            MeshId::TechConsole,
            [-15.0, -15.5, -6.0],
            [1.0, 1.0, 1.0],
            -FRAC_PI_2,
            2,
        ),
        (
            MeshId::TechConsole,
            [15.0, -15.5, -6.0],
            [1.0, 1.0, 1.0],
            FRAC_PI_2,
            2,
        ),
        (
            MeshId::TechConsole,
            [-8.3, -15.5, -42.0],
            [1.0, 1.0, 1.0],
            -FRAC_PI_2,
            2,
        ),
        (
            MeshId::SupplyCrate,
            [8.2, -15.5, -42.0],
            [1.45, 1.05, 1.15],
            0.0,
            0,
        ),
        (
            MeshId::TechConsole,
            [-13.2, -15.5, -96.0],
            [1.0, 1.0, 1.0],
            -FRAC_PI_2,
            2,
        ),
        (
            MeshId::TechConsole,
            [13.2, -15.5, -96.0],
            [1.0, 1.0, 1.0],
            FRAC_PI_2,
            2,
        ),
        (
            MeshId::FuelBarrel,
            [-13.4, -15.5, 92.0],
            [1.05, 1.15, 1.05],
            0.2,
            1,
        ),
        (
            MeshId::SupplyCrate,
            [13.2, -15.5, 92.0],
            [1.5, 1.1, 1.2],
            0.15,
            0,
        ),
        (
            MeshId::Cube,
            [-7.6, -15.46, -48.0],
            [0.22, 0.07, 14.0],
            0.0,
            3,
        ),
        (
            MeshId::Cube,
            [7.6, -15.46, 82.0],
            [0.22, 0.07, 12.0],
            0.0,
            3,
        ),
    ];
    let prop_tint = [
        fc[0] * 0.65 + 0.30,
        fc[1] * 0.65 + 0.30,
        fc[2] * 0.65 + 0.30,
        1.0,
    ];
    for &(mesh, lp, ls, yaw, style) in &CRUISER_PROPS {
        let (col, mat) = match style {
            0 => (prop_tint, MAT_WALL),
            1 => ([0.78, 0.48, 0.22, 1.0], MAT_COVER),
            2 => (prop_tint, MAT_COVER),
            _ => ([0.14, 0.16, 0.20, 1.0], MAT_WALL),
        };
        em.op(
            mesh,
            &ship.local_to_world(Vec3::from_array(lp)),
            &(rot * Quat::from_rotation_y(yaw)),
            &ls,
            &col,
            &mat,
        );
    }

    // 4. Overhead Corridor Strip Lights & Ambient Interior Point Lights
    const STRIP_LOCALS: [([f32; 3], [f32; 3]); 6] = [
        ([0.0, -7.7, -36.0], [1.4, 0.18, 12.0]),
        ([0.0, -7.7, -64.0], [1.4, 0.18, 12.0]),
        ([0.0, -7.7, -92.0], [8.0, 0.18, 1.4]),
        ([-22.0, -7.7, -55.0], [1.4, 0.18, 12.0]),
        ([22.0, -7.7, -55.0], [1.4, 0.18, 12.0]),
        ([0.0, -7.7, 82.0], [1.4, 0.18, 14.0]),
    ];
    let strip_mat = [0.0, 1.0, if red_alert { 3.2 * alert_mul } else { 2.1 }, 3.0];
    let light_radius = if red_alert { 46.0 } else { 34.0 };
    let light_intensity = if red_alert { 4.2 * alert_mul } else { 2.6 };
    for &(lp, ls) in &STRIP_LOCALS {
        let wp = ship.local_to_world(Vec3::from_array(lp));
        em.add(MeshId::Cube, &wp, &rot, &ls, &alert_col, &strip_mat);
        em.light(&wp, light_radius, &alert_col, light_intensity, 0.7);
    }

    // 5. Four Distinct Pulsing Internal Subsystem Cores
    for (si, sub) in ship.subsystems.iter().enumerate() {
        let c_loc = CapitalShip::internal_subsystem_local_pos(sub.kind);
        let mid_p = ship.local_to_world(c_loc);
        let plinth_w = if sub.kind == crate::types::SubsystemKind::Engines {
            7.6
        } else {
            5.0
        };
        let house_col = if sub.destroyed {
            CHARRED_COL
        } else {
            COVER_COL
        };
        for py in [-14.85f32, -8.15] {
            let pp = ship.local_to_world(Vec3::new(c_loc.x, py, c_loc.z));
            em.op(
                MeshId::Cube,
                &pp,
                &rot,
                &[plinth_w, 1.3, 5.4],
                &house_col,
                &MAT_COVER,
            );
        }

        if sub.destroyed {
            em.op(
                MeshId::Cylinder,
                &mid_p,
                &rot,
                &[2.2, 5.4, 2.2],
                &CHARRED_COL,
                &MAT_WALL,
            );
            if (time * 7.0 + si as f32).sin() > 0.0 {
                let red = [1.0, 0.16, 0.12, 0.92];
                let wp = ship.local_to_world(Vec3::new(c_loc.x, -9.2, c_loc.z));
                em.add(
                    MeshId::ExplosionSphere,
                    &wp,
                    &rot,
                    &[0.8; 3],
                    &red,
                    &[0.0, 1.0, 3.6, 3.0],
                );
                em.light(&mid_p, 26.0, &red, 3.2, 0.5);
            }
            continue;
        }

        let pulse = 1.0 + 0.28 * (time * 4.2 + si as f32).sin();
        let hf = clamp(sub.hit_flash * 3.0, 0.0, 1.0);
        let core_rgb = match sub.kind {
            crate::types::SubsystemKind::ShieldGenerator => [0.18, 0.86, 1.0],
            crate::types::SubsystemKind::Turrets => [1.0, 0.68, 0.16],
            crate::types::SubsystemKind::Bridge => [0.24, 0.96, 0.90],
            crate::types::SubsystemKind::Engines => [1.0, 0.46, 0.14],
        };
        let glow = [
            lerp(core_rgb[0], 1.0, hf),
            lerp(core_rgb[1], 1.0, hf),
            lerp(core_rgb[2], 1.0, hf),
            0.92,
        ];
        let em_mat = [0.0, 1.0, 2.8 * pulse + hf * 3.5, 3.0];
        let body_mat = [0.55, 0.30, 1.3 * pulse + hf * 2.5, 2.0];

        match sub.kind {
            crate::types::SubsystemKind::ShieldGenerator => {
                em.op(
                    MeshId::Cylinder,
                    &mid_p,
                    &rot,
                    &[2.2, 5.6, 2.2],
                    &glow,
                    &body_mat,
                );
                em.add(
                    MeshId::Cylinder,
                    &mid_p,
                    &rot,
                    &[2.7, 5.2, 2.7],
                    &glow,
                    &em_mat,
                );
            }
            crate::types::SubsystemKind::Turrets => {
                for dy in [-1.6f32, 0.0, 1.6] {
                    let bp = ship.local_to_world(Vec3::new(c_loc.x, c_loc.y + dy, c_loc.z));
                    em.op(MeshId::Cube, &bp, &rot, &[3.8, 1.05, 3.8], &glow, &body_mat);
                }
                em.add(MeshId::Cube, &mid_p, &rot, &[4.2, 4.6, 1.4], &glow, &em_mat);
            }
            crate::types::SubsystemKind::Bridge => {
                let s = 2.4 + 0.18 * (time * 3.5).sin();
                em.op(
                    MeshId::Cylinder,
                    &mid_p,
                    &rot,
                    &[1.2, 5.5, 1.2],
                    &COVER_COL,
                    &MAT_COVER,
                );
                em.add(
                    MeshId::ExplosionSphere,
                    &mid_p,
                    &rot,
                    &[s; 3],
                    &glow,
                    &em_mat,
                );
            }
            crate::types::SubsystemKind::Engines => {
                for &ox in &[-2.1f32, 2.1] {
                    let col_p = ship.local_to_world(Vec3::new(c_loc.x + ox, c_loc.y, c_loc.z));
                    em.op(
                        MeshId::Cylinder,
                        &col_p,
                        &rot,
                        &[1.9, 5.6, 1.9],
                        &glow,
                        &body_mat,
                    );
                    em.add(
                        MeshId::Cylinder,
                        &col_p,
                        &rot,
                        &[2.3, 5.1, 2.3],
                        &glow,
                        &em_mat,
                    );
                }
                em.add(
                    MeshId::Cube,
                    &mid_p,
                    &rot,
                    &[5.2, 1.2, 1.2],
                    &[0.26, 0.84, 1.0, 0.90],
                    &em_mat,
                );
            }
        }
        em.light(&mid_p, 42.0, &glow, 5.2, 0.35);
    }
}

#[inline(never)]
fn emit_blast_door_and_hangar_visuals(
    arch: &crate::world::ArchitectureWorld,
    time: f32,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
) {
    const LEAF_COL: [f32; 4] = [0.32, 0.35, 0.40, 1.0];
    const LEAF_MAT: [f32; 4] = [0.68, 0.34, 0.0, 2.0];
    const GLOW_MAT: [f32; 4] = [0.0, 0.9, 2.6, 3.0];

    for door in &arch.blast_doors {
        let hw = door.opening_width * 0.5;
        let clear_half = hw * smoothstep(0.0, 1.0, door.open_frac);
        let leaf_w = (hw - clear_half).max(0.0);
        let y_mid = door.center.y + door.door_height * 0.5;
        let pulse = 0.65 + 0.35 * (time * 12.0).sin();
        let status_col = match door.state {
            crate::world::BlastDoorState::Closed => [1.0, 0.18, 0.14, 1.0],
            crate::world::BlastDoorState::Open => [0.20, 0.96, 0.78, 1.0],
            _ => [pulse, 0.72 * pulse, 0.12 * pulse, 1.0],
        };
        let bars: [(f32, f32, f32, f32, f32, bool); 5] = [
            (
                0.0,
                door.opening_width - 0.35,
                door.center.y + door.door_height - 0.10,
                0.22,
                door.thickness + 0.32,
                false,
            ),
            (
                -(clear_half + leaf_w * 0.5),
                leaf_w,
                y_mid,
                door.door_height - 0.08,
                door.thickness,
                true,
            ),
            (
                clear_half + leaf_w * 0.5,
                leaf_w,
                y_mid,
                door.door_height - 0.08,
                door.thickness,
                true,
            ),
            (
                -(clear_half + 0.09),
                0.14,
                y_mid,
                door.door_height - 0.35,
                door.thickness + 0.12,
                false,
            ),
            (
                clear_half + 0.09,
                0.14,
                y_mid,
                door.door_height - 0.35,
                door.thickness + 0.12,
                false,
            ),
        ];
        let count = if leaf_w > 0.06 { 5 } else { 1 };
        for &(s_off, s_w, yc, h, t, is_leaf) in &bars[..count] {
            let (pos, sc) = if door.axis_x {
                (
                    Vec3::new(door.center.x + s_off, yc, door.center.z),
                    [s_w, h, t],
                )
            } else {
                (
                    Vec3::new(door.center.x, yc, door.center.z + s_off),
                    [t, h, s_w],
                )
            };
            let col = if is_leaf { &LEAF_COL } else { &status_col };
            let mat = if is_leaf { &LEAF_MAT } else { &GLOW_MAT };
            push_inst(
                opaque,
                MeshId::Cube,
                &pos,
                &Quat::IDENTITY,
                &sc,
                col,
                mat,
                is_leaf,
            );
        }
    }

    for bay in arch.hangar_bays.iter().flatten() {
        let fc = bay.faction.color();
        let sc = [bay.mouth_half_w * 2.0, bay.mouth_half_h * 2.0, 0.20];
        push_inst(
            additive,
            MeshId::Cube,
            &bay.mouth_center,
            &Quat::IDENTITY,
            &sc,
            &[fc[0], fc[1], fc[2], 0.11],
            &[0.0, 0.2, 1.15, 3.0],
            false,
        );
    }
}

/// Emits a Hover Tank's hull (`chassis_faction` tint), independent rotating/pitching plasma
/// turret, recoiling heavy cannon barrel, twin coaxial pods, muzzle flash flare & repulsor glow.
#[inline(never)]
pub(super) fn emit_hover_tank_instances(
    tank: &HoverTank,
    time: f32,
    eye: &Vec3,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
    lights: &mut Vec<PointLight>,
    light_scores: &mut [f32; 32],
) {
    const MAT_TANK: [f32; 4] = [0.58, 0.34, 0.0, 15.0];
    const MAT_METAL: [f32; 4] = [0.68, 0.28, 0.0, 15.0];
    const TANK_TINTS: [[f32; 4]; 3] = [
        [0.70, 0.84, 0.98, 1.0],
        [0.58, 0.44, 0.46, 1.0],
        [0.76, 0.76, 0.76, 1.0],
    ];
    const DARK_METAL: [f32; 4] = [0.24, 0.26, 0.30, 1.0];
    const GUN_METAL: [f32; 4] = [0.38, 0.41, 0.46, 1.0];

    let mut em = SceneEmitter {
        opaque,
        additive,
        lights,
        scores: light_scores,
        eye: *eye,
    };
    let tspec = vehicle_specs::tank_spec(tank.chassis_faction);
    let bob = (time * 2.6 + tank.id as f32).sin() * 0.14;
    let ripple = (time * 1.9 + tank.id as f32).sin() * 0.022;
    let hull_col = apply_hit_flash(TANK_TINTS[tank.chassis_faction as usize], tank.hit_flash);
    let accent_col = apply_hit_flash(
        [
            hull_col[0] * 0.82,
            hull_col[1] * 0.82,
            hull_col[2] * 0.85,
            1.0,
        ],
        tank.hit_flash,
    );
    let tpos = tank.position + Vec3::new(0.0, bob, 0.0);
    let hull_rot = Quat::from_euler_yxz(
        tank.yaw,
        clamp(tank.slope_pitch + ripple, -0.36, 0.36),
        clamp(tank.slope_roll + tank.visual_bank, -0.34, 0.34),
    );

    em.op_s(
        MeshId::HoverTank,
        &tpos,
        &hull_rot,
        &tspec.hull_scale,
        &hull_col,
        &MAT_TANK,
    );

    let turret_base = tpos + hull_rot.mul_vec3(Vec3::new(0.0, 2.48, 0.22));
    let turret_rot = hull_rot * Quat::from_rotation_y(wrap_angle_rad(tank.turret_yaw - tank.yaw));
    let cannon_rot = Quat::from_euler_yxz(tank.turret_yaw, tank.turret_pitch, 0.0);
    let barrel_rot = cannon_rot * Quat::from_rotation_x(-FRAC_PI_2);
    let recoil_kick = clamp(tank.recoil_timer / 0.24, 0.0, 1.0) * 0.68;

    type TurretPart = (MeshId, [f32; 3], [f32; 3], [f32; 4], [f32; 4]);
    let turret_parts: [TurretPart; 5] = [
        (
            MeshId::Cube,
            [0.0, 0.0, 0.12],
            [2.55, 0.82, 3.35],
            hull_col,
            MAT_TANK,
        ),
        (
            MeshId::Cube,
            [0.0, 0.14, 1.48],
            [2.10, 0.62, 1.15],
            accent_col,
            MAT_TANK,
        ),
        (
            MeshId::Cylinder,
            [0.0, 0.58, 0.52],
            [1.06, 0.36, 1.06],
            GUN_METAL,
            MAT_METAL,
        ),
        (
            MeshId::Cube,
            [-1.54, -0.02, -0.15],
            [0.54, 0.56, 1.78],
            GUN_METAL,
            MAT_METAL,
        ),
        (
            MeshId::Cube,
            [1.54, -0.02, -0.15],
            [0.54, 0.56, 1.78],
            GUN_METAL,
            MAT_METAL,
        ),
    ];
    for &(mesh, off, sc, col, mat) in &turret_parts {
        let p = turret_base + turret_rot.mul_vec3(Vec3::from_array(off));
        em.op_s(mesh, &p, &turret_rot, &sc, &col, &mat);
    }

    type CannonPart = (MeshId, [f32; 3], Quat, [f32; 3], [f32; 4]);
    let cannon_parts: [CannonPart; 5] = [
        (
            MeshId::Cylinder,
            [-1.54, 0.0, -1.65],
            barrel_rot,
            [0.18, 1.25, 0.18],
            DARK_METAL,
        ),
        (
            MeshId::Cylinder,
            [1.54, 0.0, -1.65],
            barrel_rot,
            [0.18, 1.25, 0.18],
            DARK_METAL,
        ),
        (
            MeshId::Cube,
            [0.0, 0.02, -1.72],
            cannon_rot,
            [0.98, 0.66, 0.96],
            DARK_METAL,
        ),
        (
            MeshId::Cylinder,
            [0.0, 0.02, -3.72 + recoil_kick],
            barrel_rot,
            [0.48, 3.85, 0.48],
            GUN_METAL,
        ),
        (
            MeshId::Cylinder,
            [0.0, 0.02, -5.62 + recoil_kick],
            barrel_rot,
            [0.64, 0.55, 0.64],
            DARK_METAL,
        ),
    ];
    for &(mesh, off, rot, sc, col) in &cannon_parts {
        let p = turret_base + cannon_rot.mul_vec3(Vec3::from_array(off));
        em.op_s(mesh, &p, &rot, &sc, &col, &MAT_METAL);
    }

    let glow_col = if tank.faction == Faction::Vanguard {
        [0.24, 0.88, 1.0, 0.86]
    } else {
        [1.0, 0.32, 0.18, 0.86]
    };
    let active_mul = if tank.pilot == PilotKind::Parked {
        0.45
    } else if tank.boosting {
        1.55
    } else {
        1.0
    };
    let rep_mat = [0.0, 1.0, 2.4 * active_mul, 3.0];
    if eye.distance_squared(tpos) < 320.0 * 320.0 {
        vehicle_specs::emit_tank_class_attachments(
            tank,
            tpos,
            hull_rot,
            turret_rot,
            cannon_rot,
            recoil_kick,
            time,
            hull_col,
            active_mul,
            em.opaque,
            em.additive,
        );
    }
    let rail_p = turret_base + cannon_rot.mul_vec3(Vec3::new(0.0, 0.02, -3.75 + recoil_kick));
    em.add(
        MeshId::Cube,
        &rail_p,
        &cannon_rot,
        &[0.62, 0.12, 2.65],
        &glow_col,
        &rep_mat,
    );
    for &side in &[-2.65f32, 2.65] {
        let cp = tpos + hull_rot.mul_vec3(Vec3::new(side, 0.24, 0.10));
        em.add(
            MeshId::Cube,
            &cp,
            &hull_rot,
            &[0.72, 0.14, 5.4],
            &glow_col,
            &rep_mat,
        );
    }
    if tank.pilot != PilotKind::Parked {
        let spd_f = clamp(tank.velocity.xz().length() / 28.0, 0.15, 1.5);
        let plume = (0.14 + 0.16 * spd_f)
            * if tank.boosting { 1.45 } else { 1.0 }
            * (1.0 + 0.10 * (time * 34.0 + tank.id as f32).sin());
        let tmat = [0.0, 1.0, if tank.boosting { 3.8 } else { 2.2 }, 3.0];
        for &side in &[-0.92f32, 0.92] {
            let ep = tpos + hull_rot.mul_vec3(Vec3::new(side, 1.38, 4.78 + plume * 2.4));
            em.add(
                MeshId::BlasterBolt,
                &ep,
                &hull_rot,
                &[0.36, 0.26, plume],
                &glow_col,
                &tmat,
            );
        }
    }

    if tank.muzzle_flash_timer > 0.0 {
        let ff = clamp(tank.muzzle_flash_timer / 0.095, 0.0, 1.0);
        let fs = 0.65 + 0.45 * ff;
        let mp = turret_base + cannon_rot.mul_vec3(Vec3::new(0.0, 0.02, -6.05 + recoil_kick));
        em.add(
            MeshId::ExplosionSphere,
            &mp,
            &cannon_rot,
            &[0.56 * fs, 0.56 * fs, 1.15 * fs],
            &glow_col,
            &[0.0, 1.0, 4.8 * ff, 3.0],
        );
        em.light(&mp, 34.0, &glow_col, 7.5 * ff, 0.6);
    }
    if tank.pilot == PilotKind::Player {
        em.light(
            &(tpos + Vec3::new(0.0, -0.4, 0.0)),
            16.0,
            &glow_col,
            if tank.boosting { 2.4 } else { 1.2 },
            1.0,
        );
    }
}

#[inline(never)]
fn trooper_armor_color(faction: Faction, class: InfantryClass) -> [f32; 4] {
    const COLORS: [[f32; 4]; 14] = [
        [0.84, 0.92, 1.0, 1.0],
        [0.68, 0.84, 1.0, 1.0],
        [0.78, 0.90, 0.96, 1.0],
        [0.88, 0.86, 0.72, 1.0],
        [0.36, 0.88, 1.0, 1.0],
        [0.24, 0.30, 0.42, 1.0],
        [0.44, 0.76, 0.98, 1.0],
        [0.70, 0.42, 0.44, 1.0],
        [0.62, 0.34, 0.36, 1.0],
        [0.54, 0.44, 0.48, 1.0],
        [0.64, 0.52, 0.42, 1.0],
        [0.94, 0.44, 0.24, 1.0],
        [0.28, 0.20, 0.26, 1.0],
        [0.48, 0.22, 0.26, 1.0],
    ];
    match faction {
        Faction::Vanguard => COLORS[class as usize],
        Faction::Dominion => COLORS[7 + class as usize],
        Faction::Neutral => [0.82, 0.80, 0.74, 1.0],
    }
}

/// Emits a hierarchically anchored procedural trooper rig (upper/lower yaw split, breathing,
/// stride bounce, sprint lean, strafe tilt, landing squash, hit flinch, 360-deg combat roll,
/// airborne tuck + glowing cyan jetpack plumes, rifle recoil kick + additive muzzle flash,
/// plus zero-shader shimmering holographic additive cloak rendering for Infiltrators).
#[inline(never)]
pub(super) fn emit_trooper_instances(
    t: &Trooper,
    time: f32,
    opaque: &mut Vec<RenderInstance>,
    additive: &mut Vec<RenderInstance>,
) {
    const MAT_ARMOR: [f32; 4] = [0.26, 0.40, 0.0, 15.0];
    const MAT_RIFLE: [f32; 4] = [0.62, 0.30, 0.0, 15.0];
    const RIFLE_COL: [f32; 4] = [0.42, 0.45, 0.50, 1.0];
    const PACK_COL: [f32; 4] = [0.78, 0.84, 0.92, 1.0];
    const JET_COL: [f32; 4] = [0.22, 0.92, 1.0, 0.90];
    const JET_CORE_COL: [f32; 4] = [0.80, 0.98, 1.0, 0.96];
    const JET_MAT: [f32; 4] = [0.0, 1.0, 4.2, 3.0];
    const JET_CORE_MAT: [f32; 4] = [0.0, 1.0, 5.4, 3.0];
    const ONE3: [f32; 3] = [1.0, 1.0, 1.0];
    const LEG_SC: [f32; 3] = [1.0, 2.05, 1.0];
    const ARM_SC: [f32; 3] = [0.84, 1.42, 0.84];

    let cloaked = t.is_cloaked();
    let shimmer = 0.5 + 0.5 * (time * 14.0 + t.id as f32).sin();
    let cloak_alpha = lerp(0.14, 0.22, shimmer);
    let cloak_col = if t.faction == Faction::Dominion {
        [0.95, 0.42, 0.52, cloak_alpha]
    } else {
        [0.38, 0.84, 1.0, cloak_alpha]
    };
    let cloak_mat = [0.0, 0.2, 1.15 + 0.35 * shimmer, 3.0];

    let base_color = trooper_armor_color(t.faction, t.class);
    let armor_color = if cloaked {
        cloak_col
    } else {
        apply_hit_flash(base_color, t.hit_flash)
    };
    let limb_color = if cloaked {
        cloak_col
    } else {
        apply_hit_flash(
            [
                base_color[0] * 0.86,
                base_color[1] * 0.86,
                base_color[2] * 0.88,
                1.0,
            ],
            t.hit_flash,
        )
    };
    let rifle_color = if cloaked { cloak_col } else { RIFLE_COL };
    let body_mat = if cloaked { cloak_mat } else { MAT_ARMOR };
    let rifle_mat = if cloaked { cloak_mat } else { MAT_RIFLE };
    let cast_shadow = !cloaked;
    let is_jet = t.class == InfantryClass::Jet;
    let scale_w = match t.class {
        InfantryClass::Heavy => 1.12,
        InfantryClass::Aegis => 1.16,
        InfantryClass::Infiltrator => 0.93,
        _ => 1.0,
    };

    let horiz_speed = Vec2::new(t.velocity.x, t.velocity.z).length();
    let speed_frac = clamp(horiz_speed / 12.0, 0.0, 1.35);
    let is_moving = horiz_speed > 0.35;
    let air_dashing = t.dodge_timer > 0.0 && !t.grounded && is_jet;
    let rolling = t.dodge_timer > 0.0 && !air_dashing;

    let stride_bob = if t.grounded && is_moving && !rolling {
        t.walk_phase.sin().abs() * 0.062 * speed_frac.min(1.0)
    } else {
        0.0
    };
    let breath = if t.grounded && !is_moving && !rolling {
        (time * 2.4 + t.id as f32).sin() * 0.018
    } else {
        0.0
    };
    let pelvis_y = 0.94 + stride_bob + breath - clamp(t.landing_squash, 0.0, 1.0) * 0.14;

    let fwd_vel = t.velocity.dot(t.forward_horizontal());
    let strafe_vel = t.velocity.dot(t.right_horizontal());
    let sprint_lean = if air_dashing {
        -0.36
    } else if t.jet_active && !rolling {
        lerp(-0.10, -0.28, clamp(fwd_vel / 12.0, 0.0, 1.0))
    } else if t.sprinting {
        -0.24
    } else if is_moving && t.grounded {
        -0.07 * speed_frac.min(1.0)
    } else if !t.grounded {
        -0.10
    } else {
        0.0
    };
    let roll_max = if t.jet_active && !rolling { 0.18 } else { 0.11 };
    let strafe_roll = clamp(-strafe_vel * (roll_max / 12.0), -roll_max, roll_max);
    let flinch_pitch = clamp(t.hit_flash * 4.5, 0.0, 1.0) * 0.16;

    let mut legs_rot = if t.jet_active && !rolling {
        Quat::from_euler_yxz(t.legs_yaw, sprint_lean * 0.45, strafe_roll * 0.55)
    } else {
        Quat::from_rotation_y(t.legs_yaw)
    };
    let mut torso_rot = Quat::from_euler_yxz(t.yaw, sprint_lean + flinch_pitch, strafe_roll);
    let mut aim_rot = Quat::from_euler_yxz(t.yaw, t.pitch, strafe_roll * 0.35);
    let mut torso_pos = t.position + Vec3::new(0.0, pelvis_y, 0.0);
    let mut pelvis_anchor = t.position + Vec3::new(0.0, pelvis_y - 0.02, 0.0);

    if rolling {
        let u = clamp(1.0 - t.dodge_timer / 0.42, 0.0, 1.0);
        let dir = if t.dodge_dir.length_squared() > 1e-4 {
            t.dodge_dir.normalize_or_zero()
        } else {
            t.forward_horizontal()
        };
        let roll_axis = Vec3::Y.cross(dir).normalize_or_zero();
        let rq = if roll_axis.length_squared() > 1e-6 {
            Quat::from_axis_angle(roll_axis, smoothstep(0.0, 1.0, u) * TAU)
        } else {
            Quat::IDENTITY
        };
        let pivot = t.position + Vec3::new(0.0, 0.72 - 0.16 * (u * PI).sin(), 0.0);
        torso_pos = pivot + rq.mul_vec3(torso_pos - pivot);
        pelvis_anchor = pivot + rq.mul_vec3(pelvis_anchor - pivot);
        torso_rot = rq * torso_rot;
        aim_rot = rq * aim_rot;
        legs_rot = rq * legs_rot;
    }

    let body_dst: &mut Vec<RenderInstance> = if cloaked { additive } else { opaque };
    let body_sc = [scale_w, 1.0, scale_w];
    push_inst(
        body_dst,
        MeshId::TrooperBody,
        &torso_pos,
        &torso_rot,
        &body_sc,
        &armor_color,
        &body_mat,
        cast_shadow,
    );
    let head_pos = torso_pos + torso_rot.mul_vec3(Vec3::new(0.0, 0.66, 0.0));
    push_inst(
        body_dst,
        MeshId::TrooperHead,
        &head_pos,
        &aim_rot,
        &ONE3,
        &armor_color,
        &body_mat,
        cast_shadow,
    );

    if is_jet && !cloaked {
        for side in [-0.15f32, 0.15] {
            let pod_pos = torso_pos + torso_rot.mul_vec3(Vec3::new(side, 0.30, 0.31));
            let pod_rot = torso_rot * Quat::from_rotation_z(side.signum() * 0.12);
            push_inst(
                body_dst,
                MeshId::Cylinder,
                &pod_pos,
                &pod_rot,
                &[0.14, 0.44, 0.14],
                &PACK_COL,
                &MAT_RIFLE,
                true,
            );
        }
    }

    let (left_leg, right_leg) = if rolling {
        (0.85, 0.62)
    } else if t.jet_active {
        let osc = 0.06 * (time * 9.0 + t.id as f32).sin();
        (-0.22 + osc, -0.34 - osc)
    } else if !t.grounded {
        (0.40, -0.24)
    } else if is_moving {
        let s = t.walk_phase.sin() * clamp(speed_frac, 0.28, 1.15) * 0.58;
        (s, -s)
    } else {
        (0.17, -0.14)
    };
    let recoil_frac = clamp(t.recoil_timer / 0.12, 0.0, 1.0);
    let arm_sway = if t.grounded && is_moving && !rolling {
        t.walk_phase.sin() * 0.08 * speed_frac.min(1.0)
    } else {
        0.0
    };
    let limbs: [(bool, f32, f32, f32, f32, f32); 4] = [
        (false, -0.17, 0.0, 0.0, left_leg, 0.034),
        (false, 0.17, 0.0, 0.0, right_leg, -0.034),
        (
            true,
            -0.30 * scale_w,
            0.46,
            0.22,
            0.94 + t.pitch * 0.65 + recoil_frac * 0.10 + arm_sway,
            0.0,
        ),
        (
            true,
            0.30 * scale_w,
            0.46,
            -0.08,
            1.14 + t.pitch * 0.80 + recoil_frac * 0.12 - arm_sway,
            0.0,
        ),
    ];
    for &(is_arm, sx, sy, lyaw, lpitch, lroll) in &limbs {
        let (base_p, base_r, sc) = if is_arm {
            (torso_pos, torso_rot, &ARM_SC)
        } else {
            (pelvis_anchor, legs_rot, &LEG_SC)
        };
        let pos = base_p + base_r.mul_vec3(Vec3::new(sx, sy, 0.0));
        let rot = base_r * Quat::from_euler_yxz(lyaw, lpitch, lroll);
        push_inst(
            body_dst,
            MeshId::TrooperLimb,
            &pos,
            &rot,
            sc,
            &limb_color,
            &body_mat,
            cast_shadow,
        );
    }

    const RIFLE_SCALES: [[f32; 3]; 7] = [
        ONE3,
        [1.22, 1.18, 1.15],
        [0.95, 0.95, 1.38],
        ONE3,
        [0.96, 0.96, 0.94],
        [0.88, 0.88, 0.86],
        [1.04, 1.02, 1.06],
    ];
    let rifle_scale = RIFLE_SCALES[t.class as usize];
    let rifle_pos = torso_pos
        + torso_rot.mul_vec3(Vec3::new(0.24 * scale_w, 0.28, -0.34 + recoil_frac * 0.085));
    let rifle_rot = aim_rot * Quat::from_rotation_x(recoil_frac * 0.095);
    push_inst(
        body_dst,
        MeshId::TrooperRifle,
        &rifle_pos,
        &rifle_rot,
        &rifle_scale,
        &rifle_color,
        &rifle_mat,
        cast_shadow,
    );

    shields::emit_riot_shield_instance(
        t, torso_pos, torso_rot, aim_rot, scale_w, rolling, cloaked, opaque, additive,
    );

    if t.muzzle_flash_timer > 0.0 && !rolling {
        let ff = clamp(t.muzzle_flash_timer / 0.055, 0.0, 1.0);
        let flash_pos = rifle_pos
            + rifle_rot.mul_vec3(Vec3::new(
                0.0,
                0.022 * rifle_scale[1],
                -0.76 * rifle_scale[2],
            ));
        let flash_col = if t.faction == Faction::Vanguard {
            [0.32, 0.94, 1.0, 0.92]
        } else {
            [1.0, 0.36, 0.20, 0.92]
        };
        let fs = 0.65 + 0.35 * ff;
        let fsc = [0.17 * fs, 0.17 * fs, 0.34 * fs];
        push_inst(
            additive,
            MeshId::ExplosionSphere,
            &flash_pos,
            &rifle_rot,
            &fsc,
            &flash_col,
            &[0.0, 1.0, 4.6 * ff, 3.0],
            false,
        );
    }

    if t.jet_active && !rolling {
        let (plume_r, base_len, amp, core_r) = if is_jet {
            (0.24f32, 0.96f32, 0.14f32, 0.11f32)
        } else {
            (0.18, 0.73, 0.10, 0.08)
        };
        let plume_len = base_len + amp * (time * 42.0 + t.id as f32).sin();
        for side in [-0.125f32, 0.125] {
            let local_rot =
                Quat::from_rotation_z(side.signum() * 0.10) * Quat::from_rotation_x(2.74);
            let exhaust_local = local_rot.mul_vec3(Vec3::Y);
            let base_local = Vec3::new(side * scale_w, 0.08, 0.34);
            let center_world =
                torso_pos + torso_rot.mul_vec3(base_local + exhaust_local * (plume_len * 0.5));
            let plume_rot = torso_rot * local_rot;
            push_inst(
                additive,
                MeshId::Cone,
                &center_world,
                &plume_rot,
                &[plume_r, plume_len, plume_r],
                &JET_COL,
                &JET_MAT,
                false,
            );
            let core_world = torso_pos + torso_rot.mul_vec3(Vec3::new(side * scale_w, 0.125, 0.33));
            push_inst(
                additive,
                MeshId::ExplosionSphere,
                &core_world,
                &torso_rot,
                &[core_r; 3],
                &JET_CORE_COL,
                &JET_CORE_MAT,
                false,
            );
        }
    }
}
