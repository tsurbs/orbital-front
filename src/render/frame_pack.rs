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

use crate::math::{Mat4, Mat4Ext, Vec3, Vec4, clamp, deg_to_rad, lerp, smoothstep};
use crate::procgen::grass::GRASS_MESH_COUNT;
use crate::render::grass::{
    CHUNK_COUNT, GRASS_MAX_ALTITUDE, GrassDrawSlice, GrassField, GrassInstance,
};
use crate::render::hud::{HudQuad, build_hud_quads};
use crate::types::{MeshData, MeshId, PointLight, RenderInstance, SceneSnapshot, Vertex};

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
    pub view_proj: Mat4,
    pub shadow_vp: Mat4,
    pub ndc_z_gl: bool,
}

/// Local-space conservative bounding sphere computed from actual `MeshData` vertices.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BoundingSphere {
    pub center: Vec3,
    pub radius: f32,
}

impl BoundingSphere {
    /// Computes an exact conservative bounding sphere around all vertices of `data`.
    #[inline(never)]
    pub fn from_mesh(data: &MeshData) -> Option<Self> {
        if data.vertices.is_empty() {
            return None;
        }
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for v in &data.vertices {
            let p = Vec3::from_array(v.position);
            min = min.min(p);
            max = max.max(p);
        }
        let center = (min + max) * 0.5;
        let mut max_r2 = 0.0f32;
        for v in &data.vertices {
            let d = Vec3::from_array(v.position) - center;
            max_r2 = max_r2.max(d.length_squared());
        }
        Some(Self {
            center,
            radius: max_r2.sqrt(),
        })
    }

    /// Transforms this local-space sphere into world space using `model`, conservatively
    /// scaling radius by max column norm plus a 5% + 0.5 m safety margin.
    #[inline]
    pub fn transform(self, model: &Mat4) -> (Vec3, f32) {
        let world_center = model.transform_point3(self.center);
        let sx = model.x_axis.truncate().length_squared();
        let sy = model.y_axis.truncate().length_squared();
        let sz = model.z_axis.truncate().length_squared();
        let max_scale = sx.max(sy).max(sz).sqrt();
        let world_radius = self.radius * max_scale * 1.05 + 0.5;
        (world_center, world_radius)
    }
}

/// Six normalized clip-space frustum planes (`dot(p.xyz, x) + p.w >= 0` is inside).
#[derive(Debug, Clone, Copy)]
pub struct Frustum {
    pub planes: [Vec4; 6],
}

impl Frustum {
    /// Extracts the 6 normalized frustum planes from a `view_proj` or `shadow_vp` matrix
    /// via Gribb-Hartmann row combinations.
    ///
    /// - `ndc_z_gl = true` (OpenGL / WebGL2): NDC Z in `[-1, +1]`.
    /// - `ndc_z_gl = false` (Metal): NDC Z in `[0, +1]` (reversed-Z infinite camera or `[0, 1]` ortho).
    #[inline(never)]
    pub fn from_matrix(m: Mat4, ndc_z_gl: bool) -> Self {
        let r0 = m.row(0);
        let r1 = m.row(1);
        let r2 = m.row(2);
        let r3 = m.row(3);

        let raw = if ndc_z_gl {
            [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r3 + r2, r3 - r2]
        } else {
            [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2]
        };

        let planes = core::array::from_fn(|i| {
            let v = raw[i];
            let len = Vec3::new(v.x, v.y, v.z).length();
            if len > 1e-6 {
                v / len
            } else {
                // Infinite far plane (Metal reversed-Z): always passes sphere test.
                Vec4::new(0.0, 0.0, 0.0, 1.0)
            }
        });
        Self { planes }
    }

    /// Returns `true` if the sphere `(center, radius)` intersects or lies inside the frustum.
    #[inline]
    pub fn intersects_sphere(&self, center: Vec3, radius: f32) -> bool {
        if !radius.is_finite() {
            return true;
        }
        for p in &self.planes {
            let dist = p.x * center.x + p.y * center.y + p.z * center.z + p.w;
            if dist < -radius {
                return false;
            }
        }
        true
    }
}

/// Front-to-back / large-occluder-first draw order so terrain, buildings, bunkers, towers,
/// cruisers, and boulders fill the depth buffer early for maximum Hardware Early-Z rejection,
/// while distant `PlanetSphere` draws last among opaque meshes.
pub const OPAQUE_DRAW_ORDER: [usize; MeshId::COUNT] = [
    // 1. Primary terrain & architectural occluders
    MeshId::Terrain.index(),
    MeshId::Cube.index(),
    MeshId::Bunker.index(),
    MeshId::Tower.index(),
    MeshId::LandingPad.index(),
    MeshId::CapitalCruiserHull.index(),
    MeshId::CapitalSubsystem.index(),
    MeshId::CommandPostBase.index(),
    MeshId::Asteroid.index(),
    // 2. Large vehicles & battle wrecks
    MeshId::HoverTank.index(),
    MeshId::VanguardFighter.index(),
    MeshId::DominionFighter.index(),
    MeshId::TankWreck.index(),
    MeshId::FighterWreck.index(),
    MeshId::ShellCrater.index(),
    // 3. Cover, props & tree trunks
    MeshId::JerseyBarrier.index(),
    MeshId::SandbagPile.index(),
    MeshId::SupplyCrate.index(),
    MeshId::FuelBarrel.index(),
    MeshId::TechConsole.index(),
    MeshId::Cylinder.index(),
    MeshId::Cone.index(),
    MeshId::TreeTrunk.index(),
    MeshId::FallenLog.index(),
    MeshId::TreeStump.index(),
    MeshId::DeadSnag.index(),
    // 4. Foliage canopies & thin structures
    MeshId::PineCanopy.index(),
    MeshId::BroadleafCanopy.index(),
    MeshId::PalmCanopy.index(),
    MeshId::ShrubCluster.index(),
    MeshId::MetalFence.index(),
    MeshId::AntennaMast.index(),
    MeshId::CommDish.index(),
    MeshId::LampPost.index(),
    // 5. Small characters & misc
    MeshId::TrooperBody.index(),
    MeshId::TrooperHead.index(),
    MeshId::TrooperLimb.index(),
    MeshId::TrooperRifle.index(),
    MeshId::CommandPostBeacon.index(),
    MeshId::BlasterBolt.index(),
    MeshId::ExplosionSphere.index(),
    MeshId::CloudPuff.index(),
    MeshId::ShieldDome.index(),
    // 6. Giant distant planet backdrop & 3D Campaign Hub biome planets LAST (Early-Z rejects occluded pixels)
    MeshId::PlanetSphere.index(),
    MeshId::HubPlanetRedCanyon.index(),
    MeshId::HubPlanetCryoTundra.index(),
    MeshId::HubPlanetVolcanicAsh.index(),
    MeshId::HubPlanetVerdantHigh.index(),
    MeshId::HubPlanetDuskSalt.index(),
];

/// Bitmask of strictly verified closed watertight CCW outward solid meshes safe for
/// `GL_CULL_FACE` (`GL_BACK`) in opaque and shadow passes (zero open edges, positive
/// signed volume, non-enterable). Open/thin/canopy/terrain/grass meshes keep culling OFF.
pub const MESH_BACKFACE_CULLABLE_MASK: u64 = (1u64 << MeshId::TrooperLimb.index())
    | (1u64 << MeshId::Bunker.index())
    | (1u64 << MeshId::Asteroid.index())
    | (1u64 << MeshId::Cube.index())
    | (1u64 << MeshId::Cylinder.index())
    | (1u64 << MeshId::Cone.index())
    | (1u64 << MeshId::PlanetSphere.index())
    | (1u64 << MeshId::SupplyCrate.index())
    | (1u64 << MeshId::SandbagPile.index())
    | (1u64 << MeshId::JerseyBarrier.index())
    | (1u64 << MeshId::TankWreck.index())
    | (1u64 << MeshId::TechConsole.index())
    | (1u64 << MeshId::HubPlanetRedCanyon.index())
    | (1u64 << MeshId::HubPlanetCryoTundra.index())
    | (1u64 << MeshId::HubPlanetVolcanicAsh.index())
    | (1u64 << MeshId::HubPlanetVerdantHigh.index())
    | (1u64 << MeshId::HubPlanetDuskSalt.index());

/// Returns `true` if `mesh_idx` is in the strictly verified watertight solid backface-cullable set.
#[inline]
pub const fn is_mesh_backface_cullable(mesh_idx: usize) -> bool {
    mesh_idx < 64 && ((MESH_BACKFACE_CULLABLE_MASK & (1u64 << mesh_idx)) != 0)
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
        view_proj,
        shadow_vp,
        ndc_z_gl,
    };

    (uniforms, basis, light_count)
}

/// Frustum-culls point lights against the camera frustum, writes up to `MAX_POINT_LIGHTS`
/// visible lights into `out`, and updates `uniforms.fx_params[3]` to the visible light count.
#[inline(never)]
pub fn pack_point_lights(
    lights: &[PointLight],
    basis: &CameraBasis,
    uniforms: &mut FrameUniforms,
    out: &mut Vec<PointLight>,
) -> usize {
    out.clear();
    if lights.is_empty() {
        uniforms.fx_params[3] = 0.0;
        return 0;
    }
    let frustum = Frustum::from_matrix(basis.view_proj, basis.ndc_z_gl);
    for &light in lights {
        let pos = Vec3::new(
            light.pos_radius[0],
            light.pos_radius[1],
            light.pos_radius[2],
        );
        let rad = light.pos_radius[3].max(1.0);
        if frustum.intersects_sphere(pos, rad + 1.0) {
            out.push(light);
            if out.len() >= MAX_POINT_LIGHTS {
                break;
            }
        }
    }
    uniforms.fx_params[3] = out.len() as f32;
    out.len()
}

/// Reusable per-frame CPU batch packer (zero steady-state heap allocations).
pub struct FramePacker {
    mesh_bounds: [Option<BoundingSphere>; MeshId::COUNT],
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
    pub culled_opaque: u32,
    pub culled_shadow: u32,
    pub culled_transparent: u32,
    pub culled_additive: u32,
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
            mesh_bounds: [None; MeshId::COUNT],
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
            culled_opaque: 0,
            culled_shadow: 0,
            culled_transparent: 0,
            culled_additive: 0,
        }
    }

    /// Updates the conservative local bounding sphere for a single `MeshId`
    /// (called at startup and whenever `Terrain` / `PlanetSphere` hot-swaps).
    #[inline]
    pub fn set_mesh_bounds(&mut self, id: MeshId, data: &MeshData) {
        self.mesh_bounds[id.index()] = BoundingSphere::from_mesh(data);
    }

    /// Updates local bounding spheres for all `MeshId` entries from a `(MeshId, MeshData)` slice.
    pub fn set_mesh_bounds_from_pairs(&mut self, meshes: &[(MeshId, MeshData)]) {
        for (id, data) in meshes {
            self.set_mesh_bounds(*id, data);
        }
    }

    /// Updates local bounding spheres from an indexed slice (`0..MeshId::COUNT`).
    pub fn set_mesh_bounds_from_slice(&mut self, meshes: &[MeshData]) {
        for (idx, data) in meshes.iter().take(MeshId::COUNT).enumerate() {
            self.mesh_bounds[idx] = BoundingSphere::from_mesh(data);
        }
    }

    #[inline]
    pub fn mesh_bounds(&self, id: MeshId) -> Option<BoundingSphere> {
        self.mesh_bounds[id.index()]
    }

    /// Frustum-culls and partitions `snapshot.opaque` and `snapshot.additive` into contiguous
    /// `[shadow | opaque | transparent | additive]` runs inside `self.staged_instances`,
    /// ordering opaque & shadow batches large-occluder-first for maximum Hardware Early-Z.
    #[inline(never)]
    pub fn prepare_instance_batches(
        &mut self,
        snapshot: &SceneSnapshot,
        basis: &CameraBasis,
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
        self.culled_opaque = 0;
        self.culled_shadow = 0;
        self.culled_transparent = 0;
        self.culled_additive = 0;

        let camera_eye = basis.eye;
        let cam_frustum = Frustum::from_matrix(basis.view_proj, basis.ndc_z_gl);
        let shadow_frustum = if record_shadows {
            Some(Frustum::from_matrix(basis.shadow_vp, basis.ndc_z_gl))
        } else {
            None
        };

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

        for inst in &snapshot.opaque {
            let idx = inst.mesh.index();
            let never_cull_cam = matches!(inst.mesh, MeshId::Terrain | MeshId::PlanetSphere);
            let world_sphere = if never_cull_cam {
                None
            } else {
                self.mesh_bounds[idx].map(|bs| bs.transform(&inst.model))
            };
            let cam_visible = world_sphere.is_none_or(|(c, r)| cam_frustum.intersects_sphere(c, r));

            if is_transparent(inst) {
                if cam_visible {
                    let p = inst.model.w_axis.truncate();
                    let dist_sq = (p - camera_eye).length_squared();
                    self.transparent_items.push((dist_sq, idx, to_gpu(inst)));
                } else {
                    self.culled_transparent += 1;
                }
            } else {
                let mut gpu_cached: Option<GpuInstance> = None;
                if cam_visible {
                    let gpu = to_gpu(inst);
                    self.opaque_buckets[idx].push(gpu);
                    gpu_cached = Some(gpu);
                } else {
                    self.culled_opaque += 1;
                }

                // Shadow casters are culled against the sun's ortho shadow frustum independently
                // of the camera frustum so off-screen structures behind the camera still cast shadows!
                if let Some(ref sh_frustum) = shadow_frustum
                    && inst.cast_shadow
                    && inst.mesh != MeshId::PlanetSphere
                {
                    let shadow_visible = inst.mesh == MeshId::Terrain
                        || world_sphere.is_none_or(|(c, r)| sh_frustum.intersects_sphere(c, r));
                    if shadow_visible {
                        let gpu = gpu_cached.unwrap_or_else(|| to_gpu(inst));
                        self.shadow_buckets[idx].push(gpu);
                    } else {
                        self.culled_shadow += 1;
                    }
                }
            }
        }

        for inst in &snapshot.additive {
            let idx = inst.mesh.index();
            let world_sphere = if matches!(inst.mesh, MeshId::Terrain | MeshId::PlanetSphere) {
                None
            } else {
                self.mesh_bounds[idx].map(|bs| bs.transform(&inst.model))
            };
            let cam_visible = world_sphere.is_none_or(|(c, r)| cam_frustum.intersects_sphere(c, r));

            if is_transparent(inst) {
                if cam_visible {
                    let p = inst.model.w_axis.truncate();
                    let dist_sq = (p - camera_eye).length_squared();
                    self.transparent_items.push((dist_sq, idx, to_gpu(inst)));
                } else {
                    self.culled_transparent += 1;
                }
            } else if cam_visible {
                self.additive_buckets[idx].push(to_gpu(inst));
            } else {
                self.culled_additive += 1;
            }
        }

        // Sort alpha-blended instances (clouds, shield domes, weather) back-to-front by distance.
        self.transparent_items
            .sort_unstable_by(|a, b| b.0.total_cmp(&a.0));

        // Pack into one contiguous GPU staging buffer using large-occluder-first ordering.
        let shadow_start = self.staged_instances.len();
        for &mesh_idx in &OPAQUE_DRAW_ORDER {
            let bucket = &self.shadow_buckets[mesh_idx];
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
        for &mesh_idx in &OPAQUE_DRAW_ORDER {
            let bucket = &self.opaque_buckets[mesh_idx];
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

        (self.opaque_range.1 + self.transparent_range.1 + self.additive_range.1) as u32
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

    // Compile-time verification that OPAQUE_DRAW_ORDER is an exact permutation of 0..MeshId::COUNT.
    let mut seen = [false; MeshId::COUNT];
    let mut i = 0;
    while i < MeshId::COUNT {
        let idx = OPAQUE_DRAW_ORDER[i];
        assert!(idx < MeshId::COUNT);
        assert!(!seen[idx]);
        seen[idx] = true;
        i += 1;
    }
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

        let (_, basis, _) = build_frame_uniforms(&snap, 1280, 720, true);
        let total = packer.prepare_instance_batches(&snap, &basis, true);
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

    #[test]
    fn frustum_culling_handles_all_six_planes_for_gl_and_metal() {
        let snap = SceneSnapshot {
            camera_eye: Vec3::new(0.0, 10.0, 0.0),
            camera_target: Vec3::new(0.0, 10.0, -50.0),
            camera_up: Vec3::Y,
            camera_fov_deg: 60.0,
            ..SceneSnapshot::default()
        };

        for ndc_z_gl in [true, false] {
            let (_, basis, _) = build_frame_uniforms(&snap, 1280, 720, ndc_z_gl);
            let f = Frustum::from_matrix(basis.view_proj, ndc_z_gl);

            // Directly in front of camera -> visible
            assert!(
                f.intersects_sphere(Vec3::new(0.0, 10.0, -50.0), 2.0),
                "front sphere must be visible (ndc_z_gl={ndc_z_gl})"
            );
            // Behind camera -> culled
            assert!(
                !f.intersects_sphere(Vec3::new(0.0, 10.0, 20.0), 2.0),
                "behind-camera sphere must be culled (ndc_z_gl={ndc_z_gl})"
            );
            // Far left / right / above / below frustum -> culled
            assert!(!f.intersects_sphere(Vec3::new(-200.0, 10.0, -50.0), 2.0));
            assert!(!f.intersects_sphere(Vec3::new(200.0, 10.0, -50.0), 2.0));
            assert!(!f.intersects_sphere(Vec3::new(0.0, 200.0, -50.0), 2.0));
            assert!(!f.intersects_sphere(Vec3::new(0.0, -200.0, -50.0), 2.0));
            // Large sphere overlapping near edge from slightly behind -> visible
            assert!(f.intersects_sphere(Vec3::new(0.0, 10.0, 3.0), 10.0));
        }
    }

    #[test]
    fn shadow_culling_keeps_offscreen_casters_and_culls_distant_ones() {
        let map = crate::terrain_math::MapSpec::generate(
            42,
            crate::terrain_math::MapOverrides::default(),
        );
        let meshes = crate::procgen::build_all_meshes(&map);
        let mut packer = FramePacker::new();
        packer.set_mesh_bounds_from_pairs(&meshes);

        let mut snap = SceneSnapshot {
            camera_eye: Vec3::new(0.0, 10.0, 0.0),
            camera_target: Vec3::new(0.0, 10.0, -50.0),
            camera_up: Vec3::Y,
            camera_fov_deg: 60.0,
            camera_altitude: 10.0,
            sun_dir: Vec3::new(0.4, 0.8, 0.4).normalize(),
            ..SceneSnapshot::default()
        };

        // 1. Visible bunker in front of camera
        snap.opaque.push(RenderInstance::new(
            MeshId::Bunker,
            Mat4::from_translation(Vec3::new(0.0, 0.0, -40.0)),
            [1.0; 4],
            [0.4, 0.5, 0.0, 2.0],
            true,
        ));
        // 2. Behind camera by 25m -> culled from camera, MUST remain in shadow pass!
        snap.opaque.push(RenderInstance::new(
            MeshId::Bunker,
            Mat4::from_translation(Vec3::new(0.0, 0.0, 25.0)),
            [1.0; 4],
            [0.4, 0.5, 0.0, 2.0],
            true,
        ));
        // 3. Far away (1200m behind camera) -> culled from BOTH camera and shadow pass!
        snap.opaque.push(RenderInstance::new(
            MeshId::Bunker,
            Mat4::from_translation(Vec3::new(0.0, 0.0, 1200.0)),
            [1.0; 4],
            [0.4, 0.5, 0.0, 2.0],
            true,
        ));

        let (_, basis, _) = build_frame_uniforms(&snap, 1280, 720, true);
        let vis = packer.prepare_instance_batches(&snap, &basis, true);
        assert_eq!(vis, 1, "only the in-front bunker is camera-visible");
        assert_eq!(packer.opaque_range.1, 1);
        assert_eq!(packer.culled_opaque, 2);
        assert_eq!(
            packer.shadow_range.1, 2,
            "in-front AND nearby behind-camera bunkers must cast shadows"
        );
        assert_eq!(
            packer.culled_shadow, 1,
            "1200m distant bunker must be culled from shadow pass"
        );
    }

    #[test]
    fn opaque_batches_draw_large_occluders_first_and_planet_last() {
        let mut packer = FramePacker::new();
        let mut snap = SceneSnapshot {
            camera_eye: Vec3::ZERO,
            camera_target: Vec3::new(0.0, 0.0, -50.0),
            ..SceneSnapshot::default()
        };
        for mesh in [
            MeshId::PlanetSphere,
            MeshId::TrooperBody,
            MeshId::Bunker,
            MeshId::Cube,
            MeshId::Terrain,
        ] {
            snap.opaque.push(RenderInstance::new(
                mesh,
                Mat4::from_translation(Vec3::new(0.0, 0.0, -30.0)),
                [1.0; 4],
                [0.2, 0.6, 0.0, 0.0],
                false,
            ));
        }

        let (_, basis, _) = build_frame_uniforms(&snap, 1280, 720, true);
        packer.prepare_instance_batches(&snap, &basis, false);
        let order: Vec<usize> = packer.opaque_batches.iter().map(|b| b.mesh_idx).collect();
        assert_eq!(
            order,
            vec![
                MeshId::Terrain.index(),
                MeshId::Cube.index(),
                MeshId::Bunker.index(),
                MeshId::TrooperBody.index(),
                MeshId::PlanetSphere.index(),
            ]
        );
    }

    #[test]
    fn real_mesh_bounding_spheres_strictly_contain_all_vertices() {
        let map = crate::terrain_math::MapSpec::generate(
            42,
            crate::terrain_math::MapOverrides::default(),
        );
        let meshes = crate::procgen::build_all_meshes(&map);
        for (id, data) in &meshes {
            let bs = BoundingSphere::from_mesh(data)
                .unwrap_or_else(|| panic!("missing bounding sphere for {id:?}"));
            assert!(bs.radius > 0.0 && bs.radius.is_finite());
            for (vi, v) in data.vertices.iter().enumerate() {
                let d = (Vec3::from_array(v.position) - bs.center).length();
                assert!(
                    d <= bs.radius + 1e-4,
                    "{id:?} v{vi} outside bounding sphere: d={d} > r={}",
                    bs.radius
                );
            }
        }
    }

    #[test]
    fn pack_point_lights_culls_offscreen_lights_and_updates_uniform_count() {
        let mut snap = SceneSnapshot {
            camera_eye: Vec3::new(0.0, 10.0, 0.0),
            camera_target: Vec3::new(0.0, 10.0, -50.0),
            camera_up: Vec3::Y,
            camera_fov_deg: 60.0,
            ..SceneSnapshot::default()
        };
        // Visible light in front
        snap.lights.push(PointLight::new(
            Vec3::new(0.0, 10.0, -30.0),
            15.0,
            [1.0, 0.5, 0.2],
            2.0,
        ));
        // Off-screen light far behind camera
        snap.lights.push(PointLight::new(
            Vec3::new(0.0, 10.0, 150.0),
            15.0,
            [0.2, 0.6, 1.0],
            2.0,
        ));
        let (mut u, basis, raw_cnt) = build_frame_uniforms(&snap, 1280, 720, true);
        assert_eq!(raw_cnt, 2);
        let mut out = Vec::with_capacity(MAX_POINT_LIGHTS);
        let vis = pack_point_lights(&snap.lights, &basis, &mut u, &mut out);
        assert_eq!(vis, 1);
        assert_eq!(out.len(), 1);
        assert_eq!(u.fx_params[3], 1.0);
    }

    #[test]
    fn busy_combat_frame_culling_benchmark_and_positive_determinants() {
        use std::time::Instant;

        let mut sim = crate::sim::Simulation::new(42);
        sim.game_phase = crate::types::GamePhase::Playing;
        let input = crate::types::InputState::default();
        for _ in 0..120 {
            let _ = sim.step(1.0 / 60.0, &input);
        }
        let snap = sim.build_snapshot(
            &crate::observability::TelemetrySnapshot::default(),
            16.0 / 9.0,
        );
        let meshes = crate::procgen::build_all_meshes(&sim.world.map);

        // Verify zero negative-determinant model matrices (guarantees backface culling never flips)
        for inst in snap.opaque.iter().chain(snap.additive.iter()) {
            let det = inst.model.determinant();
            assert!(
                det > 0.0,
                "negative/zero model determinant ({det}) on {:?}",
                inst.mesh
            );
        }

        let (mut u_after, basis, raw_lights) = build_frame_uniforms(&snap, 1280, 720, true);
        let mut visible_lights = Vec::with_capacity(MAX_POINT_LIGHTS);
        let culled_lights =
            pack_point_lights(&snap.lights, &basis, &mut u_after, &mut visible_lights);

        // BEFORE: unculled (no mesh bounds)
        let mut packer_before = FramePacker::new();
        let t0 = Instant::now();
        for _ in 0..50 {
            let _ = packer_before.prepare_instance_batches(&snap, &basis, true);
        }
        let before_us = t0.elapsed().as_secs_f64() * 1e6 / 50.0;

        // AFTER: frustum-culled with exact MeshData bounding spheres
        let mut packer_after = FramePacker::new();
        packer_after.set_mesh_bounds_from_pairs(&meshes);
        let t1 = Instant::now();
        for _ in 0..50 {
            let _ = packer_after.prepare_instance_batches(&snap, &basis, true);
        }
        let after_us = t1.elapsed().as_secs_f64() * 1e6 / 50.0;

        eprintln!(
            "BENCH combat frame: opaque {} -> {} (-{:.1}%), shadow {} -> {} (-{:.1}%), transparent {} -> {}, additive {} -> {}, lights {} -> {}, pack_cpu {:.1}us -> {:.1}us",
            packer_before.opaque_range.1,
            packer_after.opaque_range.1,
            100.0
                * (1.0
                    - packer_after.opaque_range.1 as f64
                        / packer_before.opaque_range.1.max(1) as f64),
            packer_before.shadow_range.1,
            packer_after.shadow_range.1,
            100.0
                * (1.0
                    - packer_after.shadow_range.1 as f64
                        / packer_before.shadow_range.1.max(1) as f64),
            packer_before.transparent_range.1,
            packer_after.transparent_range.1,
            packer_before.additive_range.1,
            packer_after.additive_range.1,
            raw_lights,
            culled_lights,
            before_us,
            after_us,
        );

        assert!(
            packer_after.opaque_range.1 < packer_before.opaque_range.1,
            "camera frustum culling must reduce submitted opaque instances in combat"
        );
        assert!(
            packer_after.shadow_range.1 < packer_before.shadow_range.1,
            "shadow ortho culling must reduce submitted shadow casters in combat"
        );
        assert!(packer_after.opaque_range.1 > 0);
    }
}
