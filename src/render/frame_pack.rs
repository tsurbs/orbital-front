//! Platform-independent GPU frame uniform packing, directional shadow frustum math,
//! and zero-allocation instance/HUD/grass draw-batch construction.
//!
//! Shared directly by both `src/render/metal.rs` (Metal, `ndc_z_gl = false`) and
//! `src/web.rs` (WebGL2 / OpenGL ES 3.0, `ndc_z_gl = true`) so both backends receive
//! byte-for-byte identical GPU struct layouts, lighting, grass pushers, instance batches,
//! and HUD quads.
//!
//! ## Clip-Space Z Convention (`ndc_z_gl`)
//! - **`ndc_z_gl = false` (Metal)**:
//!   - `view_proj`: Reversed-Z infinite perspective (`near = 0.25 -> NDC Z = 1.0`,
//!     `inf -> NDC Z = 0.0`, compare `GreaterEqual`, clear `0.0`).
//!   - `shadow_vp`: Right-handed orthographic `[0, 1]` (`near -> 0.0`, `far -> 1.0`,
//!     compare `LessEqual`, clear `1.0`).
//! - **`ndc_z_gl = true` (WebGL2 / OpenGL ES 3.0)**:
//!   - `view_proj`: Right-handed OpenGL perspective `[-1, +1]` (`near = 0.25 -> -1.0`,
//!     `far = 45_000.0 -> +1.0`, `gl.LEQUAL`, `gl.clearDepth(1.0)`).
//!   - `shadow_vp`: Right-handed OpenGL orthographic `[-1, +1]` (`near -> -1.0`,
//!     `far -> +1.0`, `gl.LEQUAL`, `gl.clearDepth(1.0)`). Shadow fragment lookup uses
//!     `vec3 uvd = (shadow_pos.xyz / max(shadow_pos.w, 1e-5)) * 0.5 + 0.5;`.

use core::mem::size_of;

use crate::math::{Mat4, Mat4Ext, Vec3, clamp, deg_to_rad, lerp, smoothstep};
use crate::procgen::grass::GRASS_MESH_COUNT;
use crate::render::grass::{
    CHUNK_COUNT, GRASS_MAX_ALTITUDE, GrassDrawSlice, GrassField, GrassInstance,
};
use crate::render::hud::{HudQuad, build_hud_quads};
use crate::types::{MeshId, PointLight, RenderInstance, SceneSnapshot, Vertex};

pub const SHADOW_MAP_SIZE: usize = 2048;
pub const MAX_POINT_LIGHTS: usize = 32;
pub const WEBGL_FAR_PLANE: f32 = 45_000.0;

/// 96-byte (`24` `f32`) GPU instance payload shared by scene meshes and outdoor grass.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuInstance {
    pub model: [[f32; 4]; 4],
    pub color: [f32; 4],
    pub material: [f32; 4],
}

/// 416-byte (`104` `f32`) per-frame uniform buffer matching `FrameUniforms` in MSL and GLSL.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub shadow_vp: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    pub camera_fwd: [f32; 4],
    pub camera_right: [f32; 4],
    pub camera_up: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_color: [f32; 4],
    pub screen_params: [f32; 4],
    pub fx_params: [f32; 4],
    pub biome_zenith: [f32; 4],
    pub biome_horizon: [f32; 4],
    pub biome_pole: [f32; 4],
    pub biome_ocean: [f32; 4],
    pub weather_params: [f32; 4],
    pub wind_params: [f32; 4],
    pub grass_pushers: [[f32; 4]; 4],
}

/// One contiguous instanced draw slice inside a staged instance buffer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DrawBatch {
    pub mesh_idx: usize,
    pub start: usize,
    pub count: usize,
}

/// Derived orthonormal camera basis and frustum parameters used for uniforms and culling.
#[derive(Debug, Clone, Copy)]
pub struct CameraBasis {
    pub eye: Vec3,
    pub fwd: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub aspect: f32,
    pub tan_half_fov: f32,
    pub shadow_fade: f32,
}

/// Builds the texel-snapped directional sun shadow view-projection matrix.
///
/// Uses `[0, 1]` NDC Z when `ndc_z_gl == false` (Metal) and `[-1, 1]` NDC Z when
/// `ndc_z_gl == true` (WebGL2 / OpenGL ES 3.0).
#[inline(never)]
pub fn build_shadow_matrix(
    camera_eye: Vec3,
    camera_fwd: Vec3,
    alt: f32,
    sun_dir: Vec3,
    ndc_z_gl: bool,
) -> Mat4 {
    let sun_n = if sun_dir.y < 0.2 {
        Vec3::new(sun_dir.x, 0.35, sun_dir.z).normalize_or_zero()
    } else {
        sun_dir
    };
    let half_ext = lerp(240.0, 480.0, smoothstep(40.0, 650.0, alt));
    let mut focus = camera_eye + camera_fwd * (half_ext * 0.40);
    focus.y = clamp(focus.y, 0.0, 220.0);

    let light_up = if sun_n.y.abs() > 0.96 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let light_view = Mat4::look_at_rh(sun_n * 2400.0, Vec3::ZERO, light_up);
    let focus_ls = light_view.transform_point3(focus);

    // Snap orthographic center to shadow texel increments to prevent shadow shimmering.
    let texel = (2.0 * half_ext) / (SHADOW_MAP_SIZE as f32);
    let cx = (focus_ls.x / texel).floor() * texel;
    let cy = (focus_ls.y / texel).floor() * texel;
    let dist_z = -focus_ls.z;
    let near = (dist_z - 1050.0).max(10.0);
    let far = dist_z + 1050.0;

    let ortho = if ndc_z_gl {
        Mat4::orthographic_rh_gl(
            cx - half_ext,
            cx + half_ext,
            cy - half_ext,
            cy + half_ext,
            near,
            far,
        )
    } else {
        Mat4::orthographic_rh_zo(
            cx - half_ext,
            cx + half_ext,
            cy - half_ext,
            cy + half_ext,
            near,
            far,
        )
    };
    ortho * light_view
}

/// Computes `FrameUniforms`, `CameraBasis`, and clamped point-light count (`0..=32`)
/// from a `SceneSnapshot`.
///
/// Set `ndc_z_gl = false` for Metal (`[0, 1]` reversed-Z) and `ndc_z_gl = true` for
/// WebGL2 (`[-1, 1]` forward-Z).
#[inline(never)]
pub fn build_frame_uniforms(
    snapshot: &SceneSnapshot,
    width: u32,
    height: u32,
    ndc_z_gl: bool,
) -> (FrameUniforms, CameraBasis, usize) {
    let w_f = width.max(1) as f32;
    let h_f = height.max(1) as f32;
    let aspect = (w_f / h_f).max(0.1);
    let fov_rad = deg_to_rad(clamp(snapshot.camera_fov_deg, 25.0, 120.0));
    let tan_half_fov = (fov_rad * 0.5).tan();

    let eye = snapshot.camera_eye;
    let mut cam_fwd = (snapshot.camera_target - eye).normalize_or_zero();
    if cam_fwd.length_squared() < 1e-6 {
        cam_fwd = Vec3::NEG_Z;
    }
    let mut cam_right = cam_fwd.cross(snapshot.camera_up);
    if cam_right.length_squared() < 1e-6 {
        let alt_up = if cam_fwd.y.abs() > 0.9 {
            Vec3::X
        } else {
            Vec3::Y
        };
        cam_right = cam_fwd.cross(alt_up);
    }
    cam_right = cam_right.normalize_or_zero();
    let cam_up = cam_right.cross(cam_fwd).normalize_or_zero();

    let view = Mat4::look_at_rh(eye, eye + cam_fwd, cam_up);
    let proj = if ndc_z_gl {
        Mat4::perspective_rh_gl(fov_rad, aspect, 0.25, WEBGL_FAR_PLANE)
    } else {
        Mat4::perspective_rev_z_infinite(fov_rad, aspect, 0.25)
    };
    let view_proj = proj * view;

    let mut sun_dir = snapshot.sun_dir.normalize_or_zero();
    if sun_dir.length_squared() < 1e-6 {
        sun_dir = Vec3::new(0.55, 0.68, -0.48).normalize();
    }
    let shadow_fade = 1.0 - smoothstep(680.0, 1080.0, snapshot.camera_altitude);
    let shadow_vp = build_shadow_matrix(eye, cam_fwd, snapshot.camera_altitude, sun_dir, ndc_z_gl);

    let light_count = snapshot.lights.len().min(MAX_POINT_LIGHTS);
    let uniforms = FrameUniforms {
        view_proj: view_proj.to_cols_array_2d(),
        shadow_vp: shadow_vp.to_cols_array_2d(),
        camera_pos: [eye.x, eye.y, eye.z, snapshot.camera_altitude],
        camera_fwd: [cam_fwd.x, cam_fwd.y, cam_fwd.z, aspect],
        camera_right: [cam_right.x, cam_right.y, cam_right.z, tan_half_fov * aspect],
        camera_up: [cam_up.x, cam_up.y, cam_up.z, tan_half_fov],
        sun_dir: [sun_dir.x, sun_dir.y, sun_dir.z, shadow_fade],
        sun_color: [
            snapshot.sun_color[0],
            snapshot.sun_color[1],
            snapshot.sun_color[2],
            snapshot.time,
        ],
        screen_params: [w_f, h_f, 1.0 / w_f, 1.0 / h_f],
        fx_params: [
            snapshot.reentry_intensity,
            snapshot.damage_flash,
            snapshot.speed_factor,
            light_count as f32,
        ],
        biome_zenith: snapshot.biome_uniforms[0],
        biome_horizon: snapshot.biome_uniforms[1],
        biome_pole: snapshot.biome_uniforms[2],
        biome_ocean: snapshot.biome_uniforms[3],
        weather_params: snapshot.weather_params,
        wind_params: snapshot.wind_params,
        grass_pushers: snapshot.grass_pushers,
    };

    let basis = CameraBasis {
        eye,
        fwd: cam_fwd,
        right: cam_right,
        up: cam_up,
        aspect,
        tan_half_fov,
        shadow_fade,
    };

    (uniforms, basis, light_count)
}

/// Reusable per-frame CPU batch packer (zero steady-state heap allocations).
pub struct FramePacker {
    opaque_buckets: [Vec<GpuInstance>; MeshId::COUNT],
    shadow_buckets: [Vec<GpuInstance>; MeshId::COUNT],
    additive_buckets: [Vec<GpuInstance>; MeshId::COUNT],
    transparent_items: Vec<(f32, usize, GpuInstance)>,
    pub staged_instances: Vec<GpuInstance>,
    pub shadow_batches: Vec<DrawBatch>,
    pub opaque_batches: Vec<DrawBatch>,
    pub transparent_batches: Vec<DrawBatch>,
    pub additive_batches: Vec<DrawBatch>,
    pub shadow_range: (usize, usize),
    pub opaque_range: (usize, usize),
    pub transparent_range: (usize, usize),
    pub additive_range: (usize, usize),
    pub grass_draws: Vec<GrassDrawSlice>,
    pub hud_quads: Vec<HudQuad>,
}

impl Default for FramePacker {
    fn default() -> Self {
        Self::new()
    }
}

impl FramePacker {
    #[inline(never)]
    pub fn new() -> Self {
        Self {
            opaque_buckets: core::array::from_fn(|_| Vec::new()),
            shadow_buckets: core::array::from_fn(|_| Vec::new()),
            additive_buckets: core::array::from_fn(|_| Vec::new()),
            transparent_items: Vec::with_capacity(256),
            staged_instances: Vec::with_capacity(4096),
            shadow_batches: Vec::with_capacity(MeshId::COUNT),
            opaque_batches: Vec::with_capacity(MeshId::COUNT),
            transparent_batches: Vec::with_capacity(128),
            additive_batches: Vec::with_capacity(MeshId::COUNT),
            shadow_range: (0, 0),
            opaque_range: (0, 0),
            transparent_range: (0, 0),
            additive_range: (0, 0),
            grass_draws: Vec::with_capacity(CHUNK_COUNT * 2),
            hud_quads: Vec::with_capacity(1024),
        }
    }

    /// Partitions `snapshot.opaque` and `snapshot.additive` into contiguous
    /// `[shadow | opaque | transparent | additive]` runs inside `self.staged_instances`.
    #[inline(never)]
    pub fn prepare_instance_batches(
        &mut self,
        snapshot: &SceneSnapshot,
        camera_eye: Vec3,
        record_shadows: bool,
    ) -> u32 {
        for b in &mut self.opaque_buckets {
            b.clear();
        }
        for b in &mut self.shadow_buckets {
            b.clear();
        }
        for b in &mut self.additive_buckets {
            b.clear();
        }
        self.transparent_items.clear();
        self.staged_instances.clear();
        self.shadow_batches.clear();
        self.opaque_batches.clear();
        self.transparent_batches.clear();
        self.additive_batches.clear();

        let is_transparent = |inst: &RenderInstance| -> bool {
            inst.mesh == MeshId::CloudPuff
                || inst.mesh == MeshId::ShieldDome
                || (inst.material[3] - 5.0).abs() < 0.25
                || (inst.material[3] - 7.0).abs() < 0.25
        };

        let to_gpu = |inst: &RenderInstance| -> GpuInstance {
            GpuInstance {
                model: inst.model.to_cols_array_2d(),
                color: inst.color,
                material: inst.material,
            }
        };

        let mut total = 0u32;

        for inst in &snapshot.opaque {
            total += 1;
            let gpu = to_gpu(inst);
            if is_transparent(inst) {
                let p = inst.model.w_axis.truncate();
                let dist_sq = (p - camera_eye).length_squared();
                self.transparent_items
                    .push((dist_sq, inst.mesh.index(), gpu));
            } else {
                let idx = inst.mesh.index();
                self.opaque_buckets[idx].push(gpu);
                if record_shadows && inst.cast_shadow && inst.mesh != MeshId::PlanetSphere {
                    self.shadow_buckets[idx].push(gpu);
                }
            }
        }

        for inst in &snapshot.additive {
            total += 1;
            let gpu = to_gpu(inst);
            if is_transparent(inst) {
                let p = inst.model.w_axis.truncate();
                let dist_sq = (p - camera_eye).length_squared();
                self.transparent_items
                    .push((dist_sq, inst.mesh.index(), gpu));
            } else {
                self.additive_buckets[inst.mesh.index()].push(gpu);
            }
        }

        // Sort alpha-blended instances (clouds, shield domes, weather) back-to-front by distance.
        self.transparent_items
            .sort_unstable_by(|a, b| b.0.total_cmp(&a.0));

        // Pack into one contiguous GPU staging buffer and record per-pass ranges & draw batches.
        let shadow_start = self.staged_instances.len();
        for (mesh_idx, bucket) in self.shadow_buckets.iter().enumerate() {
            if !bucket.is_empty() {
                let start = self.staged_instances.len();
                self.staged_instances.extend_from_slice(bucket);
                self.shadow_batches.push(DrawBatch {
                    mesh_idx,
                    start,
                    count: bucket.len(),
                });
            }
        }
        self.shadow_range = (shadow_start, self.staged_instances.len() - shadow_start);

        let opaque_start = self.staged_instances.len();
        for (mesh_idx, bucket) in self.opaque_buckets.iter().enumerate() {
            if !bucket.is_empty() {
                let start = self.staged_instances.len();
                self.staged_instances.extend_from_slice(bucket);
                self.opaque_batches.push(DrawBatch {
                    mesh_idx,
                    start,
                    count: bucket.len(),
                });
            }
        }
        self.opaque_range = (opaque_start, self.staged_instances.len() - opaque_start);

        // Coalesce adjacent sorted transparent items sharing the same MeshId into instanced runs.
        let transparent_start = self.staged_instances.len();
        for &(_, mesh_idx, gpu) in &self.transparent_items {
            let idx = self.staged_instances.len();
            self.staged_instances.push(gpu);
            if let Some(last) = self.transparent_batches.last_mut()
                && last.mesh_idx == mesh_idx
                && last.start + last.count == idx
            {
                last.count += 1;
            } else {
                self.transparent_batches.push(DrawBatch {
                    mesh_idx,
                    start: idx,
                    count: 1,
                });
            }
        }
        self.transparent_range = (
            transparent_start,
            self.staged_instances.len() - transparent_start,
        );

        let additive_start = self.staged_instances.len();
        for (mesh_idx, bucket) in self.additive_buckets.iter().enumerate() {
            if !bucket.is_empty() {
                let start = self.staged_instances.len();
                self.staged_instances.extend_from_slice(bucket);
                self.additive_batches.push(DrawBatch {
                    mesh_idx,
                    start,
                    count: bucket.len(),
                });
            }
        }
        self.additive_range = (additive_start, self.staged_instances.len() - additive_start);

        total
    }

    /// Frustum- and distance-culls outdoor grass chunks into `self.grass_draws` and returns
    /// total visible grass instance count.
    #[inline(never)]
    pub fn collect_grass(
        &mut self,
        grass_field: &GrassField,
        snapshot: &SceneSnapshot,
        basis: &CameraBasis,
    ) -> u32 {
        if grass_field.is_active() && snapshot.camera_altitude <= GRASS_MAX_ALTITUDE {
            grass_field.collect_visible_draws(
                basis.eye,
                basis.fwd,
                basis.right,
                basis.up,
                basis.tan_half_fov,
                basis.aspect,
                &mut self.grass_draws,
            );
            let mut count = 0u32;
            for d in &self.grass_draws {
                count += d.count as u32;
            }
            count
        } else {
            self.grass_draws.clear();
            0
        }
    }

    /// Packs visible grass slices into a compact contiguous `GrassInstance` buffer grouped
    /// by grass mesh kind (`MeshId::COUNT + 0..GRASS_MESH_COUNT`, at most 4 draw calls)
    /// for minimal per-frame WebGL2 instance uploads.
    #[inline(never)]
    pub fn pack_grass_contiguous(
        &self,
        grass_field: &GrassField,
        out_instances: &mut Vec<GrassInstance>,
        out_batches: &mut Vec<DrawBatch>,
    ) {
        out_instances.clear();
        out_batches.clear();
        if self.grass_draws.is_empty() {
            return;
        }
        let pool = grass_field.instances();
        for mesh_idx in 0..GRASS_MESH_COUNT {
            let start = out_instances.len();
            for draw in &self.grass_draws {
                if draw.mesh_idx == mesh_idx && draw.count > 0 {
                    out_instances.extend_from_slice(&pool[draw.start..draw.start + draw.count]);
                }
            }
            let count = out_instances.len() - start;
            if count > 0 {
                out_batches.push(DrawBatch {
                    mesh_idx: MeshId::COUNT + mesh_idx,
                    start,
                    count,
                });
            }
        }
    }

    /// Generates GPU-instanced 2D HUD quads into `self.hud_quads`.
    #[inline(never)]
    pub fn pack_hud(&mut self, snapshot: &SceneSnapshot, width: u32, height: u32) {
        build_hud_quads(
            &snapshot.hud,
            snapshot.camera_eye,
            width.max(1) as f32,
            height.max(1) as f32,
            snapshot.time,
            &mut self.hud_quads,
        );
    }
}

const _: () = {
    assert!(size_of::<Vertex>() == 48);
    assert!(size_of::<GpuInstance>() == 96);
    assert!(size_of::<GrassInstance>() == 96);
    assert!(size_of::<FrameUniforms>() == 416);
    assert!(size_of::<PointLight>() == 32);
    assert!(size_of::<HudQuad>() == 64);
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Quat;

    #[test]
    fn frame_uniforms_match_between_metal_and_webgl2_with_exact_ndc_z_conventions() {
        let mut snap = SceneSnapshot {
            camera_eye: Vec3::new(10.0, 42.0, 120.0),
            camera_target: Vec3::new(0.0, 12.0, 0.0),
            camera_altitude: 42.0,
            camera_fov_deg: 65.0,
            time: 12.5,
            reentry_intensity: 0.25,
            damage_flash: 0.15,
            speed_factor: 0.60,
            ..SceneSnapshot::default()
        };
        snap.lights.push(PointLight::new(
            Vec3::new(5.0, 10.0, -20.0),
            50.0,
            [1.0, 0.5, 0.2],
            3.0,
        ));

        let (u_mtl, b_mtl, l_mtl) = build_frame_uniforms(&snap, 1280, 720, false);
        let (u_gl, b_gl, l_gl) = build_frame_uniforms(&snap, 1280, 720, true);

        assert_eq!(l_mtl, 1);
        assert_eq!(l_gl, 1);
        assert_eq!(u_mtl.camera_pos, u_gl.camera_pos);
        assert_eq!(u_mtl.camera_fwd, u_gl.camera_fwd);
        assert_eq!(u_mtl.camera_right, u_gl.camera_right);
        assert_eq!(u_mtl.camera_up, u_gl.camera_up);
        assert_eq!(u_mtl.sun_dir, u_gl.sun_dir);
        assert_eq!(u_mtl.sun_color, u_gl.sun_color);
        assert_eq!(u_mtl.screen_params, u_gl.screen_params);
        assert_eq!(u_mtl.fx_params, u_gl.fx_params);
        assert_eq!(u_mtl.biome_zenith, u_gl.biome_zenith);
        assert_eq!(u_mtl.biome_horizon, u_gl.biome_horizon);
        assert_eq!(u_mtl.biome_pole, u_gl.biome_pole);
        assert_eq!(u_mtl.biome_ocean, u_gl.biome_ocean);
        assert_eq!(u_mtl.weather_params, u_gl.weather_params);
        assert_eq!(u_mtl.wind_params, u_gl.wind_params);
        assert_eq!(u_mtl.grass_pushers, u_gl.grass_pushers);
        assert_eq!(b_mtl.eye, b_gl.eye);
        assert_eq!(b_mtl.fwd, b_gl.fwd);

        // Same world point must project to identical screen X,Y in both Metal and WebGL2,
        // while Z follows Metal reversed-[0,1] vs WebGL2 forward-[-1,1].
        let vp_mtl = Mat4::from_cols_array_2d(&u_mtl.view_proj);
        let vp_gl = Mat4::from_cols_array_2d(&u_gl.view_proj);
        let pt_near = b_mtl.eye + b_mtl.fwd * 25.0 + b_mtl.right * 4.0;
        let pt_far = b_mtl.eye + b_mtl.fwd * 400.0 + b_mtl.right * 4.0;

        let ndc_mtl_n = vp_mtl.project_point3(pt_near);
        let ndc_gl_n = vp_gl.project_point3(pt_near);
        let ndc_mtl_f = vp_mtl.project_point3(pt_far);
        let ndc_gl_f = vp_gl.project_point3(pt_far);

        assert!((ndc_mtl_n.x - ndc_gl_n.x).abs() < 1e-5);
        assert!((ndc_mtl_n.y - ndc_gl_n.y).abs() < 1e-5);
        assert!((ndc_mtl_f.x - ndc_gl_f.x).abs() < 1e-5);
        assert!((ndc_mtl_f.y - ndc_gl_f.y).abs() < 1e-5);

        // Metal reversed-Z: nearer point has LARGER NDC Z in (0, 1).
        assert!(ndc_mtl_n.z > ndc_mtl_f.z && ndc_mtl_f.z > 0.0 && ndc_mtl_n.z < 1.0);
        // WebGL2 standard OpenGL Z: nearer point has SMALLER NDC Z in (-1, 1).
        assert!(ndc_gl_n.z < ndc_gl_f.z && ndc_gl_n.z > -1.0 && ndc_gl_f.z < 1.0);

        // Shadow matrix parity: identical X/Y, depth [0,1] (Metal) vs [-1,1] (GL) mapped identically via *0.5+0.5.
        let svp_mtl = Mat4::from_cols_array_2d(&u_mtl.shadow_vp);
        let svp_gl = Mat4::from_cols_array_2d(&u_gl.shadow_vp);
        let sp_mtl = svp_mtl.project_point3(snap.camera_target);
        let sp_gl = svp_gl.project_point3(snap.camera_target);
        assert!((sp_mtl.x - sp_gl.x).abs() < 1e-5);
        assert!((sp_mtl.y - sp_gl.y).abs() < 1e-5);
        assert!(
            ((sp_gl.z * 0.5 + 0.5) - sp_mtl.z).abs() < 1e-4,
            "GL shadow z*0.5+0.5 ({}) must match Metal shadow z ({})",
            sp_gl.z * 0.5 + 0.5,
            sp_mtl.z
        );
    }

    #[test]
    fn frame_packer_partitions_sorts_and_records_exact_per_pass_ranges() {
        let mut packer = FramePacker::new();
        let mut snap = SceneSnapshot {
            camera_eye: Vec3::ZERO,
            ..SceneSnapshot::default()
        };
        // 2 shadow-casting opaque bunkers + 1 non-shadow PlanetSphere
        snap.opaque.push(RenderInstance::new(
            MeshId::Bunker,
            Mat4::from_translation(Vec3::new(0.0, 0.0, -30.0)),
            [1.0; 4],
            [0.4, 0.5, 0.0, 2.0],
            true,
        ));
        snap.opaque.push(RenderInstance::new(
            MeshId::Bunker,
            Mat4::from_translation(Vec3::new(10.0, 0.0, -40.0)),
            [1.0; 4],
            [0.4, 0.5, 0.0, 2.0],
            true,
        ));
        snap.opaque.push(RenderInstance::new(
            MeshId::PlanetSphere,
            Mat4::from_translation(Vec3::new(0.0, -12000.0, 0.0)),
            [1.0; 4],
            [0.05, 0.85, 0.0, 6.0],
            true,
        ));
        // 2 clouds at different distances (should sort back-to-front and coalesce into 1 batch)
        snap.additive.push(RenderInstance::new(
            MeshId::CloudPuff,
            Mat4::from_translation(Vec3::new(0.0, 0.0, -50.0)),
            [1.0; 4],
            [0.0, 1.0, 0.0, 5.0],
            false,
        ));
        snap.additive.push(RenderInstance::new(
            MeshId::CloudPuff,
            Mat4::from_translation(Vec3::new(0.0, 0.0, -200.0)),
            [0.9, 0.9, 0.9, 1.0],
            [0.0, 1.0, 0.0, 5.0],
            false,
        ));
        // 1 additive blaster bolt
        snap.additive.push(RenderInstance::new(
            MeshId::BlasterBolt,
            Mat4::from_scale_rotation_translation(
                Vec3::ONE,
                Quat::IDENTITY,
                Vec3::new(0.0, 5.0, -15.0),
            ),
            [0.2, 0.8, 1.0, 1.0],
            [0.0, 0.2, 3.0, 3.0],
            false,
        ));

        let total = packer.prepare_instance_batches(&snap, Vec3::ZERO, true);
        assert_eq!(total, 6);
        // Shadow: 2 bunkers only (PlanetSphere excluded from shadow map)
        assert_eq!(packer.shadow_range, (0, 2));
        assert_eq!(packer.shadow_batches.len(), 1);
        assert_eq!(packer.shadow_batches[0].mesh_idx, MeshId::Bunker.index());
        // Opaque: 2 bunkers + 1 planet sphere
        assert_eq!(packer.opaque_range, (2, 3));
        assert_eq!(packer.opaque_batches.len(), 2);
        // Transparent: 2 clouds coalesced and sorted back-to-front (z = -200 before z = -50)
        assert_eq!(packer.transparent_range, (5, 2));
        assert_eq!(packer.transparent_batches.len(), 1);
        assert_eq!(
            packer.staged_instances[packer.transparent_range.0].model[3][2],
            -200.0
        );
        assert_eq!(
            packer.staged_instances[packer.transparent_range.0 + 1].model[3][2],
            -50.0
        );
        // Additive: 1 blaster bolt
        assert_eq!(packer.additive_range, (7, 1));
        assert_eq!(packer.additive_batches.len(), 1);
        assert_eq!(
            packer.additive_batches[0].mesh_idx,
            MeshId::BlasterBolt.index()
        );
    }
}
