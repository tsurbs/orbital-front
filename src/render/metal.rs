//! Native zero-dependency macOS Metal HDR Renderer.
//!
//! Pipeline stages per frame:
//! 1. Directional `2048x2048` `Depth32Float` shadow map (fades cleanly above 900m into orbit)
//! 2. Reversed-Z (`Depth32Float`, clear `0.0`, `GreaterEqual`) `RGBA16Float` HDR main pass:
//!    - Procedural space-to-ground sky + starfield + nebula
//!    - Instanced Cook-Torrance PBR opaque geometry + 32 dynamic point lights
//!    - Back-to-front sorted alpha-blended `CloudPuff` & `ShieldDome` pass
//!    - Additive HDR glow pass (`BlasterBolt`, `CommandPostBeacon`, `ExplosionSphere`, plumes)
//! 3. 3-level Kawase HDR bloom pyramid (`1/2`, `1/4`, `1/8`)
//! 4. ACES Filmic tonemap + re-entry plasma + boost speed streaks + damage vignette + dithering
//! 5. Single-draw-call GPU-instanced 2D Battlefront HUD & procedural 5x7 bitmap font

#![cfg(target_os = "macos")]

use core::ffi::c_void;
use core::mem::{size_of, transmute};
use std::path::Path;
use std::time::Instant;

use crate::math::{Mat4, Vec3, clamp, deg_to_rad, lerp, smoothstep};
use crate::platform::objc::{
    AutoreleasePool, Id, NIL, Sel, cls, msg_id, msg_id_id, msg_id_usize, msg_void, msg_void_id,
    msg_void_u8, msg_void_usize, nsstring, nsstring_to_string, objc_msgSend, release, retain, sel,
};
use crate::render::RenderStats;
use crate::render::font::{ATLAS_HEIGHT, ATLAS_WIDTH, build_font_atlas};
use crate::render::hud::{HudQuad, build_hud_quads};
use crate::render::png::write_bgra_png;
use crate::render::shaders::SHADER_SOURCE;
use crate::types::{MeshData, MeshId, PointLight, RenderInstance, SceneSnapshot, Vertex};

#[link(name = "Metal", kind = "framework")]
unsafe extern "C" {
    fn MTLCreateSystemDefaultDevice() -> Id;
}

const SHADOW_MAP_SIZE: usize = 2048;
const MAX_POINT_LIGHTS: usize = 32;
const RING_SLOTS: usize = 3;

const MTL_PIXEL_FORMAT_R8_UNORM: usize = 10;
const MTL_PIXEL_FORMAT_BGRA8_UNORM: usize = 80;
const MTL_PIXEL_FORMAT_RGBA16_FLOAT: usize = 115;
const MTL_PIXEL_FORMAT_DEPTH32_FLOAT: usize = 252;

const MTL_RESOURCE_STORAGE_SHARED: usize = 0;
const MTL_STORAGE_MODE_SHARED: usize = 0;
const MTL_STORAGE_MODE_PRIVATE: usize = 2;

const MTL_TEXTURE_USAGE_SHADER_READ: usize = 1;
const MTL_TEXTURE_USAGE_RENDER_TARGET: usize = 4;

const MTL_LOAD_DONT_CARE: usize = 0;
const MTL_LOAD_LOAD: usize = 1;
const MTL_LOAD_CLEAR: usize = 2;

const MTL_STORE_DONT_CARE: usize = 0;
const MTL_STORE_STORE: usize = 1;

const MTL_COMPARE_LESS_EQUAL: usize = 3;
const MTL_COMPARE_GREATER_EQUAL: usize = 6;
const MTL_COMPARE_ALWAYS: usize = 7;

const MTL_BLEND_ZERO: usize = 0;
const MTL_BLEND_ONE: usize = 1;
const MTL_BLEND_SRC_ALPHA: usize = 4;
const MTL_BLEND_ONE_MINUS_SRC_ALPHA: usize = 5;
const MTL_BLEND_OP_ADD: usize = 0;

const MTL_PRIMITIVE_TRIANGLE: usize = 3;
const MTL_INDEX_TYPE_UINT32: usize = 1;
const MTL_CULL_NONE: usize = 0;
const MTL_WINDING_CCW: usize = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct MTLClearColor {
    red: f64,
    green: f64,
    blue: f64,
    alpha: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct MTLOrigin {
    x: usize,
    y: usize,
    z: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct MTLSize {
    width: usize,
    height: usize,
    depth: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct MTLRegion {
    origin: MTLOrigin,
    size: MTLSize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct GpuInstance {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    material: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct FrameUniforms {
    view_proj: [[f32; 4]; 4],
    shadow_vp: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    camera_fwd: [f32; 4],
    camera_right: [f32; 4],
    camera_up: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    screen_params: [f32; 4],
    fx_params: [f32; 4],
    biome_zenith: [f32; 4],
    biome_horizon: [f32; 4],
    biome_pole: [f32; 4],
    biome_ocean: [f32; 4],
    weather_params: [f32; 4],
}

struct GpuMesh {
    vertex_buf: Id,
    index_buf: Id,
    index_count: usize,
}

impl Default for GpuMesh {
    fn default() -> Self {
        Self {
            vertex_buf: NIL,
            index_buf: NIL,
            index_count: 0,
        }
    }
}

struct FrameSlot {
    uniform_buf: Id,
    light_buf: Id,
    instance_buf: Id,
    instance_cap: usize,
    hud_buf: Id,
    hud_cap: usize,
    in_flight_cmd: Id,
}

#[derive(Clone, Copy)]
enum BlendMode {
    Opaque,
    Alpha,
    Additive,
    BloomAdd,
}

struct PipelineCache {
    shadow: Id,
    sky: Id,
    opaque: Id,
    transparent: Id,
    additive: Id,
    bloom_extract: Id,
    bloom_down: Id,
    bloom_up: Id,
    composite: Id,
    hud: Id,
}

struct RenderTargets {
    hdr_tex: Id,
    depth_tex: Id,
    bloom_0: Id,
    bloom_1: Id,
    bloom_2: Id,
    offscreen_tex: Id,
}

impl Default for RenderTargets {
    fn default() -> Self {
        Self {
            hdr_tex: NIL,
            depth_tex: NIL,
            bloom_0: NIL,
            bloom_1: NIL,
            bloom_2: NIL,
            offscreen_tex: NIL,
        }
    }
}

#[derive(Clone, Copy)]
struct DrawBatch {
    mesh_idx: usize,
    start: usize,
    count: usize,
}

pub struct MetalRenderer {
    device: Id,
    queue: Id,
    metal_layer: Id,
    width: u32,
    height: u32,
    headless: bool,

    pipelines: PipelineCache,
    dss_none: Id,
    dss_shadow: Id,
    dss_rev_z_write: Id,
    dss_rev_z_read: Id,

    shadow_tex: Id,
    font_tex: Id,
    targets: RenderTargets,

    meshes: [GpuMesh; MeshId::COUNT],
    slots: [FrameSlot; RING_SLOTS],
    frame_index: usize,

    // Reusable per-frame CPU scratch buffers (zero steady-state heap allocations)
    opaque_buckets: [Vec<GpuInstance>; MeshId::COUNT],
    shadow_buckets: [Vec<GpuInstance>; MeshId::COUNT],
    additive_buckets: [Vec<GpuInstance>; MeshId::COUNT],
    transparent_items: Vec<(f32, usize, GpuInstance)>,
    staged_instances: Vec<GpuInstance>,
    shadow_batches: Vec<DrawBatch>,
    opaque_batches: Vec<DrawBatch>,
    transparent_batches: Vec<DrawBatch>,
    additive_batches: Vec<DrawBatch>,
    hud_quads: Vec<HudQuad>,
    readback_buf: Vec<u8>,
}

impl MetalRenderer {
    pub fn new(width: u32, height: u32, headless: bool) -> Result<Self, String> {
        let _pool = AutoreleasePool::new();
        let width = width.max(1);
        let height = height.max(1);

        unsafe {
            let device = MTLCreateSystemDefaultDevice();
            if device.is_null() {
                return Err("MTLCreateSystemDefaultDevice returned null".to_string());
            }
            let queue = msg_id(device, sel(c"newCommandQueue"));
            if queue.is_null() {
                release(device);
                return Err("Metal newCommandQueue failed".to_string());
            }

            let library = match compile_shader_library(device, SHADER_SOURCE) {
                Ok(lib) => lib,
                Err(e) => {
                    release(queue);
                    release(device);
                    return Err(e);
                }
            };

            let pipelines = match build_pipelines(device, library) {
                Ok(p) => p,
                Err(e) => {
                    release(library);
                    release(queue);
                    release(device);
                    return Err(e);
                }
            };
            release(library);

            let dss_none = create_depth_state(device, MTL_COMPARE_ALWAYS, false)?;
            let dss_shadow = create_depth_state(device, MTL_COMPARE_LESS_EQUAL, true)?;
            let dss_rev_z_write = create_depth_state(device, MTL_COMPARE_GREATER_EQUAL, true)?;
            let dss_rev_z_read = create_depth_state(device, MTL_COMPARE_GREATER_EQUAL, false)?;

            let shadow_tex = create_texture_2d(
                device,
                MTL_PIXEL_FORMAT_DEPTH32_FLOAT,
                SHADOW_MAP_SIZE,
                SHADOW_MAP_SIZE,
                MTL_TEXTURE_USAGE_RENDER_TARGET | MTL_TEXTURE_USAGE_SHADER_READ,
                MTL_STORAGE_MODE_PRIVATE,
            )?;

            let font_tex = create_font_texture(device)?;

            let s0 = create_frame_slot(device, 4096, 2048)?;
            let s1 = create_frame_slot(device, 4096, 2048)?;
            let s2 = create_frame_slot(device, 4096, 2048)?;

            let mut renderer = Self {
                device,
                queue,
                metal_layer: NIL,
                width,
                height,
                headless,
                pipelines,
                dss_none,
                dss_shadow,
                dss_rev_z_write,
                dss_rev_z_read,
                shadow_tex,
                font_tex,
                targets: RenderTargets::default(),
                meshes: core::array::from_fn(|_| GpuMesh::default()),
                slots: [s0, s1, s2],
                frame_index: 0,
                opaque_buckets: core::array::from_fn(|_| Vec::new()),
                shadow_buckets: core::array::from_fn(|_| Vec::new()),
                additive_buckets: core::array::from_fn(|_| Vec::new()),
                transparent_items: Vec::with_capacity(256),
                staged_instances: Vec::with_capacity(4096),
                shadow_batches: Vec::with_capacity(MeshId::COUNT),
                opaque_batches: Vec::with_capacity(MeshId::COUNT),
                transparent_batches: Vec::with_capacity(128),
                additive_batches: Vec::with_capacity(MeshId::COUNT),
                hud_quads: Vec::with_capacity(1024),
                readback_buf: Vec::new(),
            };

            renderer.allocate_size_dependent_targets(width, height)?;
            Ok(renderer)
        }
    }

    pub fn upload_meshes(&mut self, meshes: &[(MeshId, MeshData)]) {
        let _pool = AutoreleasePool::new();
        self.wait_all_slots();
        unsafe {
            for (mesh_id, data) in meshes {
                let idx = mesh_id.index();
                release(self.meshes[idx].vertex_buf);
                release(self.meshes[idx].index_buf);
                self.meshes[idx] = GpuMesh::default();

                if data.vertices.is_empty() || data.indices.is_empty() {
                    continue;
                }
                let v_bytes = core::mem::size_of_val(data.vertices.as_slice());
                let i_bytes = core::mem::size_of_val(data.indices.as_slice());
                let v_buf = new_buffer_with_bytes(
                    self.device,
                    data.vertices.as_ptr() as *const c_void,
                    v_bytes,
                );
                let i_buf = new_buffer_with_bytes(
                    self.device,
                    data.indices.as_ptr() as *const c_void,
                    i_bytes,
                );
                if !v_buf.is_null() && !i_buf.is_null() {
                    self.meshes[idx] = GpuMesh {
                        vertex_buf: v_buf,
                        index_buf: i_buf,
                        index_count: data.indices.len(),
                    };
                } else {
                    release(v_buf);
                    release(i_buf);
                }
            }
        }
    }

    pub fn attach_metal_layer(&mut self, layer: *mut c_void) {
        self.metal_layer = layer;
        if !layer.is_null() {
            let _pool = AutoreleasePool::new();
            unsafe {
                msg_void_id(layer, sel(c"setDevice:"), self.device);
            }
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if w == self.width && h == self.height {
            return;
        }
        let _pool = AutoreleasePool::new();
        self.wait_all_slots();
        self.width = w;
        self.height = h;
        let _ = self.allocate_size_dependent_targets(w, h);
    }

    fn allocate_size_dependent_targets(&mut self, w: u32, h: u32) -> Result<(), String> {
        unsafe {
            self.release_size_dependent_targets();
            let wu = w as usize;
            let hu = h as usize;
            let rw_usage = MTL_TEXTURE_USAGE_RENDER_TARGET | MTL_TEXTURE_USAGE_SHADER_READ;

            self.targets.hdr_tex = create_texture_2d(
                self.device,
                MTL_PIXEL_FORMAT_RGBA16_FLOAT,
                wu,
                hu,
                rw_usage,
                MTL_STORAGE_MODE_PRIVATE,
            )?;
            self.targets.depth_tex = create_texture_2d(
                self.device,
                MTL_PIXEL_FORMAT_DEPTH32_FLOAT,
                wu,
                hu,
                MTL_TEXTURE_USAGE_RENDER_TARGET,
                MTL_STORAGE_MODE_PRIVATE,
            )?;
            self.targets.bloom_0 = create_texture_2d(
                self.device,
                MTL_PIXEL_FORMAT_RGBA16_FLOAT,
                (wu / 2).max(1),
                (hu / 2).max(1),
                rw_usage,
                MTL_STORAGE_MODE_PRIVATE,
            )?;
            self.targets.bloom_1 = create_texture_2d(
                self.device,
                MTL_PIXEL_FORMAT_RGBA16_FLOAT,
                (wu / 4).max(1),
                (hu / 4).max(1),
                rw_usage,
                MTL_STORAGE_MODE_PRIVATE,
            )?;
            self.targets.bloom_2 = create_texture_2d(
                self.device,
                MTL_PIXEL_FORMAT_RGBA16_FLOAT,
                (wu / 8).max(1),
                (hu / 8).max(1),
                rw_usage,
                MTL_STORAGE_MODE_PRIVATE,
            )?;
            self.targets.offscreen_tex = create_texture_2d(
                self.device,
                MTL_PIXEL_FORMAT_BGRA8_UNORM,
                wu,
                hu,
                MTL_TEXTURE_USAGE_RENDER_TARGET | MTL_TEXTURE_USAGE_SHADER_READ,
                MTL_STORAGE_MODE_SHARED,
            )?;
            Ok(())
        }
    }

    unsafe fn release_size_dependent_targets(&mut self) {
        unsafe {
            release(self.targets.hdr_tex);
            release(self.targets.depth_tex);
            release(self.targets.bloom_0);
            release(self.targets.bloom_1);
            release(self.targets.bloom_2);
            release(self.targets.offscreen_tex);
        }
        self.targets = RenderTargets::default();
    }

    fn wait_all_slots(&mut self) {
        unsafe {
            for slot in &mut self.slots {
                if !slot.in_flight_cmd.is_null() {
                    msg_void(slot.in_flight_cmd, sel(c"waitUntilCompleted"));
                    release(slot.in_flight_cmd);
                    slot.in_flight_cmd = NIL;
                }
            }
        }
    }

    pub fn render_frame(&mut self, snapshot: &SceneSnapshot) -> RenderStats {
        let start = Instant::now();
        let _pool = AutoreleasePool::new();
        let use_swapchain = !self.headless && !self.metal_layer.is_null();

        unsafe {
            let (drawable, target_tex) = if use_swapchain {
                let drw = msg_id(self.metal_layer, sel(c"nextDrawable"));
                if drw.is_null() {
                    return RenderStats {
                        draw_calls: 0,
                        instances: 0,
                        render_ms: start.elapsed().as_secs_f32() * 1000.0,
                    };
                }
                let tex = msg_id(drw, sel(c"texture"));
                (drw, tex)
            } else {
                (NIL, self.targets.offscreen_tex)
            };

            let (draw_calls, instances) =
                self.encode_and_submit(snapshot, target_tex, drawable, false);
            RenderStats {
                draw_calls,
                instances,
                render_ms: start.elapsed().as_secs_f32() * 1000.0,
            }
        }
    }

    pub fn render_to_png(
        &mut self,
        snapshot: &SceneSnapshot,
        path: &Path,
    ) -> Result<RenderStats, String> {
        let start = Instant::now();
        let _pool = AutoreleasePool::new();

        let (draw_calls, instances) =
            unsafe { self.encode_and_submit(snapshot, self.targets.offscreen_tex, NIL, true) };

        let w = self.width as usize;
        let h = self.height as usize;
        let bpr = w * 4;
        let total = bpr * h;
        if self.readback_buf.len() < total {
            self.readback_buf.resize(total, 0);
        }

        unsafe {
            let get_bytes: unsafe extern "C" fn(Id, Sel, *mut c_void, usize, MTLRegion, usize) =
                transmute(objc_msgSend as *const ());
            let region = MTLRegion {
                origin: MTLOrigin { x: 0, y: 0, z: 0 },
                size: MTLSize {
                    width: w,
                    height: h,
                    depth: 1,
                },
            };
            get_bytes(
                self.targets.offscreen_tex,
                sel(c"getBytes:bytesPerRow:fromRegion:mipmapLevel:"),
                self.readback_buf.as_mut_ptr() as *mut c_void,
                bpr,
                region,
                0,
            );
        }

        write_bgra_png(
            path,
            self.width,
            self.height,
            &self.readback_buf[..total],
            bpr,
        )?;

        Ok(RenderStats {
            draw_calls,
            instances,
            render_ms: start.elapsed().as_secs_f32() * 1000.0,
        })
    }

    unsafe fn encode_and_submit(
        &mut self,
        snapshot: &SceneSnapshot,
        target_tex: Id,
        drawable: Id,
        wait_sync: bool,
    ) -> (u32, u32) {
        let slot_idx = self.frame_index % RING_SLOTS;
        self.frame_index = self.frame_index.wrapping_add(1);

        // Wait for the GPU to finish with this ring slot before overwriting its buffers.
        unsafe {
            let prev = self.slots[slot_idx].in_flight_cmd;
            if !prev.is_null() {
                msg_void(prev, sel(c"waitUntilCompleted"));
                release(prev);
                self.slots[slot_idx].in_flight_cmd = NIL;
            }
        }

        // 1. Build camera basis, reversed-Z infinite projection, and directional shadow frustum.
        let w_f = self.width as f32;
        let h_f = self.height as f32;
        let aspect = (w_f / h_f.max(1.0)).max(0.1);
        let fov_rad = deg_to_rad(clamp(snapshot.camera_fov_deg, 25.0, 120.0));
        let tan_half_fov = (fov_rad * 0.5).tan();

        let eye = snapshot.camera_eye;
        let mut cam_fwd = (snapshot.camera_target - eye).normalize_or_zero();
        if cam_fwd.length_sq() < 1e-6 {
            cam_fwd = Vec3::FORWARD;
        }
        let mut cam_right = cam_fwd.cross(snapshot.camera_up);
        if cam_right.length_sq() < 1e-6 {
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
        let proj = Mat4::perspective_rev_z_infinite(fov_rad, aspect, 0.25);
        let view_proj = proj * view;

        let mut sun_dir = snapshot.sun_dir.normalize_or_zero();
        if sun_dir.length_sq() < 1e-6 {
            sun_dir = Vec3::new(0.55, 0.68, -0.48).normalize();
        }
        let shadow_fade = 1.0 - smoothstep(680.0, 1080.0, snapshot.camera_altitude);
        let shadow_vp = build_shadow_matrix(eye, cam_fwd, snapshot.camera_altitude, sun_dir);

        let light_count = snapshot.lights.len().min(MAX_POINT_LIGHTS);
        let uniforms = FrameUniforms {
            view_proj: view_proj.cols,
            shadow_vp: shadow_vp.cols,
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
        };

        // 2. Partition instances into shadow, opaque, sorted transparent (CloudPuff/ShieldDome), & additive.
        let total_instances = self.prepare_instance_batches(snapshot, eye, shadow_fade > 0.01);

        // 3. Generate GPU-instanced 2D HUD quads.
        build_hud_quads(
            &snapshot.hud,
            eye,
            w_f,
            h_f,
            snapshot.time,
            &mut self.hud_quads,
        );

        // 4. Upload per-frame uniforms, point lights, instances, and HUD quads to ring slot.
        unsafe {
            self.upload_slot_buffers(slot_idx, &uniforms, &snapshot.lights[..light_count]);
        }

        // 5. Encode Metal command buffer passes.
        let mut draw_calls = 0u32;
        unsafe {
            let cmd = msg_id(self.queue, sel(c"commandBuffer"));
            if cmd.is_null() {
                return (0, total_instances);
            }

            let slot = &self.slots[slot_idx];

            // Pass 1: Directional Shadow Map (when below upper atmosphere)
            if shadow_fade > 0.01 && !self.shadow_batches.is_empty() {
                let rpd = make_depth_only_rpd(self.shadow_tex, 1.0);
                let enc = msg_id_id(cmd, sel(c"renderCommandEncoderWithDescriptor:"), rpd);
                if !enc.is_null() {
                    msg_void_id(enc, sel(c"setRenderPipelineState:"), self.pipelines.shadow);
                    msg_void_id(enc, sel(c"setDepthStencilState:"), self.dss_shadow);
                    msg_void_usize(enc, sel(c"setCullMode:"), MTL_CULL_NONE);
                    msg_void_usize(enc, sel(c"setFrontFacingWinding:"), MTL_WINDING_CCW);
                    set_depth_bias(enc, 2.0, 2.5, 0.05);
                    set_vertex_buffer(enc, slot.uniform_buf, 0, 2);

                    for batch in &self.shadow_batches {
                        draw_calls += draw_mesh_batch(
                            enc,
                            &self.meshes[batch.mesh_idx],
                            slot.instance_buf,
                            batch.start,
                            batch.count,
                        );
                    }
                    msg_void(enc, sel(c"endEncoding"));
                }
            }

            // Pass 2: Main Reversed-Z HDR Scene Pass (Sky + Opaque + Transparent + Additive)
            {
                let rpd = make_hdr_scene_rpd(self.targets.hdr_tex, self.targets.depth_tex);
                let enc = msg_id_id(cmd, sel(c"renderCommandEncoderWithDescriptor:"), rpd);
                if !enc.is_null() {
                    msg_void_usize(enc, sel(c"setCullMode:"), MTL_CULL_NONE);
                    msg_void_usize(enc, sel(c"setFrontFacingWinding:"), MTL_WINDING_CCW);

                    // 2a: Procedural Atmosphere + Space Sky Backdrop
                    msg_void_id(enc, sel(c"setRenderPipelineState:"), self.pipelines.sky);
                    msg_void_id(enc, sel(c"setDepthStencilState:"), self.dss_none);
                    set_fragment_buffer(enc, slot.uniform_buf, 0, 0);
                    draw_primitives(enc, 0, 3);
                    draw_calls += 1;

                    // 2b: Instanced PBR Opaque Pass
                    if !self.opaque_batches.is_empty() {
                        msg_void_id(enc, sel(c"setRenderPipelineState:"), self.pipelines.opaque);
                        msg_void_id(enc, sel(c"setDepthStencilState:"), self.dss_rev_z_write);
                        set_vertex_buffer(enc, slot.uniform_buf, 0, 2);
                        set_fragment_buffer(enc, slot.uniform_buf, 0, 0);
                        set_fragment_buffer(enc, slot.light_buf, 0, 1);
                        set_fragment_texture(enc, self.shadow_tex, 0);

                        for batch in &self.opaque_batches {
                            draw_calls += draw_mesh_batch(
                                enc,
                                &self.meshes[batch.mesh_idx],
                                slot.instance_buf,
                                batch.start,
                                batch.count,
                            );
                        }
                    }

                    // 2c: Back-to-Front Sorted Alpha-Blended Pass (CloudPuff & ShieldDome)
                    if !self.transparent_batches.is_empty() {
                        msg_void_id(
                            enc,
                            sel(c"setRenderPipelineState:"),
                            self.pipelines.transparent,
                        );
                        msg_void_id(enc, sel(c"setDepthStencilState:"), self.dss_rev_z_read);
                        set_vertex_buffer(enc, slot.uniform_buf, 0, 2);
                        set_fragment_buffer(enc, slot.uniform_buf, 0, 0);

                        for batch in &self.transparent_batches {
                            draw_calls += draw_mesh_batch(
                                enc,
                                &self.meshes[batch.mesh_idx],
                                slot.instance_buf,
                                batch.start,
                                batch.count,
                            );
                        }
                    }

                    // 2d: Additive HDR Glow Pass (BlasterBolt, Beacons, Explosions)
                    if !self.additive_batches.is_empty() {
                        msg_void_id(
                            enc,
                            sel(c"setRenderPipelineState:"),
                            self.pipelines.additive,
                        );
                        msg_void_id(enc, sel(c"setDepthStencilState:"), self.dss_rev_z_read);
                        set_vertex_buffer(enc, slot.uniform_buf, 0, 2);
                        set_fragment_buffer(enc, slot.uniform_buf, 0, 0);

                        for batch in &self.additive_batches {
                            draw_calls += draw_mesh_batch(
                                enc,
                                &self.meshes[batch.mesh_idx],
                                slot.instance_buf,
                                batch.start,
                                batch.count,
                            );
                        }
                    }

                    msg_void(enc, sel(c"endEncoding"));
                }
            }

            // Passes 3..7: 3-Level Kawase HDR Bloom Pyramid
            draw_calls += encode_fullscreen_tex_pass(
                cmd,
                self.targets.bloom_0,
                MTL_LOAD_DONT_CARE,
                self.pipelines.bloom_extract,
                self.targets.hdr_tex,
            );
            draw_calls += encode_fullscreen_tex_pass(
                cmd,
                self.targets.bloom_1,
                MTL_LOAD_DONT_CARE,
                self.pipelines.bloom_down,
                self.targets.bloom_0,
            );
            draw_calls += encode_fullscreen_tex_pass(
                cmd,
                self.targets.bloom_2,
                MTL_LOAD_DONT_CARE,
                self.pipelines.bloom_down,
                self.targets.bloom_1,
            );
            draw_calls += encode_fullscreen_tex_pass(
                cmd,
                self.targets.bloom_1,
                MTL_LOAD_LOAD,
                self.pipelines.bloom_up,
                self.targets.bloom_2,
            );
            draw_calls += encode_fullscreen_tex_pass(
                cmd,
                self.targets.bloom_0,
                MTL_LOAD_LOAD,
                self.pipelines.bloom_up,
                self.targets.bloom_1,
            );

            // Pass 8: Final Composite (Bloom + ACES Filmic + Screen FX) + Instanced 2D GPU HUD
            {
                let rpd = make_color_rpd(target_tex, MTL_LOAD_DONT_CARE);
                let enc = msg_id_id(cmd, sel(c"renderCommandEncoderWithDescriptor:"), rpd);
                if !enc.is_null() {
                    msg_void_usize(enc, sel(c"setCullMode:"), MTL_CULL_NONE);

                    // 8a: Composite + ACES Filmic Tonemapping
                    msg_void_id(
                        enc,
                        sel(c"setRenderPipelineState:"),
                        self.pipelines.composite,
                    );
                    set_fragment_buffer(enc, slot.uniform_buf, 0, 0);
                    set_fragment_texture(enc, self.targets.hdr_tex, 0);
                    set_fragment_texture(enc, self.targets.bloom_0, 1);
                    draw_primitives(enc, 0, 3);
                    draw_calls += 1;

                    // 8b: Single-Draw-Call Instanced 2D HUD + Bitmap Font
                    if !self.hud_quads.is_empty() {
                        msg_void_id(enc, sel(c"setRenderPipelineState:"), self.pipelines.hud);
                        set_vertex_buffer(enc, slot.hud_buf, 0, 0);
                        set_vertex_buffer(enc, slot.uniform_buf, 0, 1);
                        set_fragment_texture(enc, self.font_tex, 0);
                        draw_primitives_instanced(enc, 0, 6, self.hud_quads.len());
                        draw_calls += 1;
                    }

                    msg_void(enc, sel(c"endEncoding"));
                }
            }

            if !drawable.is_null() {
                msg_void_id(cmd, sel(c"presentDrawable:"), drawable);
            }
            msg_void(cmd, sel(c"commit"));

            if wait_sync {
                msg_void(cmd, sel(c"waitUntilCompleted"));
            } else {
                self.slots[slot_idx].in_flight_cmd = retain(cmd);
            }
        }

        (draw_calls, total_instances)
    }

    fn prepare_instance_batches(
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
                model: inst.model.cols,
                color: inst.color,
                material: inst.material,
            }
        };

        let mut total = 0u32;

        for inst in &snapshot.opaque {
            total += 1;
            let gpu = to_gpu(inst);
            if is_transparent(inst) {
                let p = Vec3::new(
                    inst.model.cols[3][0],
                    inst.model.cols[3][1],
                    inst.model.cols[3][2],
                );
                let dist_sq = (p - camera_eye).length_sq();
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
                let p = Vec3::new(
                    inst.model.cols[3][0],
                    inst.model.cols[3][1],
                    inst.model.cols[3][2],
                );
                let dist_sq = (p - camera_eye).length_sq();
                self.transparent_items
                    .push((dist_sq, inst.mesh.index(), gpu));
            } else {
                self.additive_buckets[inst.mesh.index()].push(gpu);
            }
        }

        // Sort alpha-blended instances (clouds, shield domes) back-to-front by camera distance.
        self.transparent_items
            .sort_unstable_by(|a, b| b.0.total_cmp(&a.0));

        // Pack into one contiguous GPU staging buffer and record draw batches.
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

        // Coalesce adjacent sorted transparent items sharing the same MeshId into instanced runs.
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

        total
    }

    unsafe fn upload_slot_buffers(
        &mut self,
        slot_idx: usize,
        uniforms: &FrameUniforms,
        lights: &[PointLight],
    ) {
        let device = self.device;
        let slot = &mut self.slots[slot_idx];

        unsafe {
            // Uniforms
            let u_ptr = msg_id(slot.uniform_buf, sel(c"contents")) as *mut FrameUniforms;
            if !u_ptr.is_null() {
                core::ptr::write(u_ptr, *uniforms);
            }

            // Dynamic point lights (up to 32)
            if !lights.is_empty() {
                let l_ptr = msg_id(slot.light_buf, sel(c"contents")) as *mut PointLight;
                if !l_ptr.is_null() {
                    core::ptr::copy_nonoverlapping(lights.as_ptr(), l_ptr, lights.len());
                }
            }

            // Grow shared instance buffer if needed
            if self.staged_instances.len() > slot.instance_cap {
                let new_cap = self.staged_instances.len().next_power_of_two().max(4096);
                let new_buf = new_buffer_with_length(device, new_cap * size_of::<GpuInstance>());
                if !new_buf.is_null() {
                    release(slot.instance_buf);
                    slot.instance_buf = new_buf;
                    slot.instance_cap = new_cap;
                }
            }
            if !self.staged_instances.is_empty() {
                let count = self.staged_instances.len().min(slot.instance_cap);
                let dst = msg_id(slot.instance_buf, sel(c"contents")) as *mut GpuInstance;
                if !dst.is_null() {
                    core::ptr::copy_nonoverlapping(self.staged_instances.as_ptr(), dst, count);
                }
            }

            // Grow shared HUD buffer if needed
            if self.hud_quads.len() > slot.hud_cap {
                let new_cap = self.hud_quads.len().next_power_of_two().max(2048);
                let new_buf = new_buffer_with_length(device, new_cap * size_of::<HudQuad>());
                if !new_buf.is_null() {
                    release(slot.hud_buf);
                    slot.hud_buf = new_buf;
                    slot.hud_cap = new_cap;
                }
            }
            if !self.hud_quads.is_empty() {
                let count = self.hud_quads.len().min(slot.hud_cap);
                let dst = msg_id(slot.hud_buf, sel(c"contents")) as *mut HudQuad;
                if !dst.is_null() {
                    core::ptr::copy_nonoverlapping(self.hud_quads.as_ptr(), dst, count);
                }
            }
        }
    }
}

impl Drop for MetalRenderer {
    fn drop(&mut self) {
        let _pool = AutoreleasePool::new();
        self.wait_all_slots();
        unsafe {
            self.release_size_dependent_targets();
            release(self.shadow_tex);
            release(self.font_tex);
            release(self.dss_none);
            release(self.dss_shadow);
            release(self.dss_rev_z_write);
            release(self.dss_rev_z_read);

            release(self.pipelines.shadow);
            release(self.pipelines.sky);
            release(self.pipelines.opaque);
            release(self.pipelines.transparent);
            release(self.pipelines.additive);
            release(self.pipelines.bloom_extract);
            release(self.pipelines.bloom_down);
            release(self.pipelines.bloom_up);
            release(self.pipelines.composite);
            release(self.pipelines.hud);

            for m in &mut self.meshes {
                release(m.vertex_buf);
                release(m.index_buf);
            }
            for s in &mut self.slots {
                release(s.uniform_buf);
                release(s.light_buf);
                release(s.instance_buf);
                release(s.hud_buf);
            }
            release(self.queue);
            release(self.device);
        }
    }
}

fn build_shadow_matrix(camera_eye: Vec3, camera_fwd: Vec3, alt: f32, sun_dir: Vec3) -> Mat4 {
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
        Vec3::UP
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

    let ortho = Mat4::orthographic_rh_zo(
        cx - half_ext,
        cx + half_ext,
        cy - half_ext,
        cy + half_ext,
        near,
        far,
    );
    ortho * light_view
}

unsafe fn compile_shader_library(device: Id, source: &str) -> Result<Id, String> {
    let ns_src = unsafe { nsstring(source) };
    let mut err: Id = NIL;
    let f: unsafe extern "C" fn(Id, Sel, Id, Id, *mut Id) -> Id =
        unsafe { transmute(objc_msgSend as *const ()) };
    let lib = unsafe {
        f(
            device,
            sel(c"newLibraryWithSource:options:error:"),
            ns_src,
            NIL,
            &mut err,
        )
    };
    if lib.is_null() {
        let msg = if !err.is_null() {
            let desc = unsafe { msg_id(err, sel(c"localizedDescription")) };
            unsafe { nsstring_to_string(desc) }
        } else {
            "unknown Metal shader compilation error".to_string()
        };
        return Err(format!("Metal shader compilation failed: {msg}"));
    }
    Ok(lib)
}

unsafe fn get_function(library: Id, name: &str) -> Result<Id, String> {
    let ns_name = unsafe { nsstring(name) };
    let func = unsafe { msg_id_id(library, sel(c"newFunctionWithName:"), ns_name) };
    if func.is_null() {
        return Err(format!("Metal shader function not found: {name}"));
    }
    Ok(func)
}

unsafe fn build_pipeline(
    device: Id,
    library: Id,
    vs_name: &str,
    fs_name: Option<&str>,
    color_fmt: usize,
    depth_fmt: usize,
    blend: BlendMode,
) -> Result<Id, String> {
    let vs = unsafe { get_function(library, vs_name)? };
    let fs = match fs_name {
        Some(name) => match unsafe { get_function(library, name) } {
            Ok(f) => f,
            Err(e) => {
                unsafe { release(vs) };
                return Err(e);
            }
        },
        None => NIL,
    };

    let desc = unsafe {
        let alloc = msg_id(cls(c"MTLRenderPipelineDescriptor"), sel(c"alloc"));
        msg_id(alloc, sel(c"init"))
    };
    unsafe {
        msg_void_id(desc, sel(c"setVertexFunction:"), vs);
        if !fs.is_null() {
            msg_void_id(desc, sel(c"setFragmentFunction:"), fs);
        }
        if color_fmt != 0 {
            let atts = msg_id(desc, sel(c"colorAttachments"));
            let att0 = msg_id_usize(atts, sel(c"objectAtIndexedSubscript:"), 0);
            msg_void_usize(att0, sel(c"setPixelFormat:"), color_fmt);
            match blend {
                BlendMode::Opaque => {
                    msg_void_u8(att0, sel(c"setBlendingEnabled:"), 0);
                }
                BlendMode::Alpha => {
                    msg_void_u8(att0, sel(c"setBlendingEnabled:"), 1);
                    msg_void_usize(att0, sel(c"setRgbBlendOperation:"), MTL_BLEND_OP_ADD);
                    msg_void_usize(att0, sel(c"setAlphaBlendOperation:"), MTL_BLEND_OP_ADD);
                    msg_void_usize(att0, sel(c"setSourceRGBBlendFactor:"), MTL_BLEND_SRC_ALPHA);
                    msg_void_usize(
                        att0,
                        sel(c"setDestinationRGBBlendFactor:"),
                        MTL_BLEND_ONE_MINUS_SRC_ALPHA,
                    );
                    msg_void_usize(att0, sel(c"setSourceAlphaBlendFactor:"), MTL_BLEND_ONE);
                    msg_void_usize(
                        att0,
                        sel(c"setDestinationAlphaBlendFactor:"),
                        MTL_BLEND_ONE_MINUS_SRC_ALPHA,
                    );
                }
                BlendMode::Additive => {
                    msg_void_u8(att0, sel(c"setBlendingEnabled:"), 1);
                    msg_void_usize(att0, sel(c"setRgbBlendOperation:"), MTL_BLEND_OP_ADD);
                    msg_void_usize(att0, sel(c"setAlphaBlendOperation:"), MTL_BLEND_OP_ADD);
                    msg_void_usize(att0, sel(c"setSourceRGBBlendFactor:"), MTL_BLEND_SRC_ALPHA);
                    msg_void_usize(att0, sel(c"setDestinationRGBBlendFactor:"), MTL_BLEND_ONE);
                    msg_void_usize(att0, sel(c"setSourceAlphaBlendFactor:"), MTL_BLEND_ZERO);
                    msg_void_usize(att0, sel(c"setDestinationAlphaBlendFactor:"), MTL_BLEND_ONE);
                }
                BlendMode::BloomAdd => {
                    msg_void_u8(att0, sel(c"setBlendingEnabled:"), 1);
                    msg_void_usize(att0, sel(c"setRgbBlendOperation:"), MTL_BLEND_OP_ADD);
                    msg_void_usize(att0, sel(c"setAlphaBlendOperation:"), MTL_BLEND_OP_ADD);
                    msg_void_usize(att0, sel(c"setSourceRGBBlendFactor:"), MTL_BLEND_ONE);
                    msg_void_usize(att0, sel(c"setDestinationRGBBlendFactor:"), MTL_BLEND_ONE);
                    msg_void_usize(att0, sel(c"setSourceAlphaBlendFactor:"), MTL_BLEND_ONE);
                    msg_void_usize(att0, sel(c"setDestinationAlphaBlendFactor:"), MTL_BLEND_ONE);
                }
            }
        }
        if depth_fmt != 0 {
            msg_void_usize(desc, sel(c"setDepthAttachmentPixelFormat:"), depth_fmt);
        }
    }

    let mut err: Id = NIL;
    let create_fn: unsafe extern "C" fn(Id, Sel, Id, *mut Id) -> Id =
        unsafe { transmute(objc_msgSend as *const ()) };
    let pso = unsafe {
        create_fn(
            device,
            sel(c"newRenderPipelineStateWithDescriptor:error:"),
            desc,
            &mut err,
        )
    };

    unsafe {
        release(desc);
        release(vs);
        release(fs);
    }

    if pso.is_null() {
        let msg = if !err.is_null() {
            let d = unsafe { msg_id(err, sel(c"localizedDescription")) };
            unsafe { nsstring_to_string(d) }
        } else {
            "unknown pipeline creation error".to_string()
        };
        return Err(format!("Metal pipeline '{vs_name}' failed: {msg}"));
    }
    Ok(pso)
}

unsafe fn build_pipelines(device: Id, lib: Id) -> Result<PipelineCache, String> {
    unsafe {
        Ok(PipelineCache {
            shadow: build_pipeline(
                device,
                lib,
                "vs_shadow",
                None,
                0,
                MTL_PIXEL_FORMAT_DEPTH32_FLOAT,
                BlendMode::Opaque,
            )?,
            sky: build_pipeline(
                device,
                lib,
                "vs_fullscreen",
                Some("fs_sky"),
                MTL_PIXEL_FORMAT_RGBA16_FLOAT,
                MTL_PIXEL_FORMAT_DEPTH32_FLOAT,
                BlendMode::Opaque,
            )?,
            opaque: build_pipeline(
                device,
                lib,
                "vs_scene",
                Some("fs_opaque"),
                MTL_PIXEL_FORMAT_RGBA16_FLOAT,
                MTL_PIXEL_FORMAT_DEPTH32_FLOAT,
                BlendMode::Opaque,
            )?,
            transparent: build_pipeline(
                device,
                lib,
                "vs_scene",
                Some("fs_transparent"),
                MTL_PIXEL_FORMAT_RGBA16_FLOAT,
                MTL_PIXEL_FORMAT_DEPTH32_FLOAT,
                BlendMode::Alpha,
            )?,
            additive: build_pipeline(
                device,
                lib,
                "vs_scene",
                Some("fs_additive"),
                MTL_PIXEL_FORMAT_RGBA16_FLOAT,
                MTL_PIXEL_FORMAT_DEPTH32_FLOAT,
                BlendMode::Additive,
            )?,
            bloom_extract: build_pipeline(
                device,
                lib,
                "vs_fullscreen",
                Some("fs_bloom_extract"),
                MTL_PIXEL_FORMAT_RGBA16_FLOAT,
                0,
                BlendMode::Opaque,
            )?,
            bloom_down: build_pipeline(
                device,
                lib,
                "vs_fullscreen",
                Some("fs_bloom_down"),
                MTL_PIXEL_FORMAT_RGBA16_FLOAT,
                0,
                BlendMode::Opaque,
            )?,
            bloom_up: build_pipeline(
                device,
                lib,
                "vs_fullscreen",
                Some("fs_bloom_up"),
                MTL_PIXEL_FORMAT_RGBA16_FLOAT,
                0,
                BlendMode::BloomAdd,
            )?,
            composite: build_pipeline(
                device,
                lib,
                "vs_fullscreen",
                Some("fs_composite"),
                MTL_PIXEL_FORMAT_BGRA8_UNORM,
                0,
                BlendMode::Opaque,
            )?,
            hud: build_pipeline(
                device,
                lib,
                "vs_hud",
                Some("fs_hud"),
                MTL_PIXEL_FORMAT_BGRA8_UNORM,
                0,
                BlendMode::Alpha,
            )?,
        })
    }
}

unsafe fn create_depth_state(
    device: Id,
    compare_fn: usize,
    write_enabled: bool,
) -> Result<Id, String> {
    unsafe {
        let alloc = msg_id(cls(c"MTLDepthStencilDescriptor"), sel(c"alloc"));
        let desc = msg_id(alloc, sel(c"init"));
        msg_void_usize(desc, sel(c"setDepthCompareFunction:"), compare_fn);
        msg_void_u8(desc, sel(c"setDepthWriteEnabled:"), u8::from(write_enabled));
        let state = msg_id_id(device, sel(c"newDepthStencilStateWithDescriptor:"), desc);
        release(desc);
        if state.is_null() {
            return Err("newDepthStencilStateWithDescriptor failed".to_string());
        }
        Ok(state)
    }
}

unsafe fn create_texture_2d(
    device: Id,
    pixel_format: usize,
    width: usize,
    height: usize,
    usage: usize,
    storage_mode: usize,
) -> Result<Id, String> {
    unsafe {
        let f: unsafe extern "C" fn(Id, Sel, usize, usize, usize, u8) -> Id =
            transmute(objc_msgSend as *const ());
        let desc = f(
            cls(c"MTLTextureDescriptor"),
            sel(c"texture2DDescriptorWithPixelFormat:width:height:mipmapped:"),
            pixel_format,
            width.max(1),
            height.max(1),
            0,
        );
        msg_void_usize(desc, sel(c"setUsage:"), usage);
        msg_void_usize(desc, sel(c"setStorageMode:"), storage_mode);
        let tex = msg_id_id(device, sel(c"newTextureWithDescriptor:"), desc);
        if tex.is_null() {
            return Err(format!(
                "newTextureWithDescriptor failed ({width}x{height}, fmt={pixel_format})"
            ));
        }
        Ok(tex)
    }
}

unsafe fn create_font_texture(device: Id) -> Result<Id, String> {
    let atlas = build_font_atlas();
    let tex = unsafe {
        create_texture_2d(
            device,
            MTL_PIXEL_FORMAT_R8_UNORM,
            ATLAS_WIDTH as usize,
            ATLAS_HEIGHT as usize,
            MTL_TEXTURE_USAGE_SHADER_READ,
            MTL_STORAGE_MODE_SHARED,
        )?
    };
    unsafe {
        let replace_fn: unsafe extern "C" fn(Id, Sel, MTLRegion, usize, *const c_void, usize) =
            transmute(objc_msgSend as *const ());
        let region = MTLRegion {
            origin: MTLOrigin { x: 0, y: 0, z: 0 },
            size: MTLSize {
                width: ATLAS_WIDTH as usize,
                height: ATLAS_HEIGHT as usize,
                depth: 1,
            },
        };
        replace_fn(
            tex,
            sel(c"replaceRegion:mipmapLevel:withBytes:bytesPerRow:"),
            region,
            0,
            atlas.as_ptr() as *const c_void,
            ATLAS_WIDTH as usize,
        );
    }
    Ok(tex)
}

unsafe fn new_buffer_with_length(device: Id, len: usize) -> Id {
    let f: unsafe extern "C" fn(Id, Sel, usize, usize) -> Id =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe {
        f(
            device,
            sel(c"newBufferWithLength:options:"),
            len.max(64),
            MTL_RESOURCE_STORAGE_SHARED,
        )
    }
}

unsafe fn new_buffer_with_bytes(device: Id, ptr: *const c_void, len: usize) -> Id {
    let f: unsafe extern "C" fn(Id, Sel, *const c_void, usize, usize) -> Id =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe {
        f(
            device,
            sel(c"newBufferWithBytes:length:options:"),
            ptr,
            len,
            MTL_RESOURCE_STORAGE_SHARED,
        )
    }
}

unsafe fn create_frame_slot(
    device: Id,
    instance_cap: usize,
    hud_cap: usize,
) -> Result<FrameSlot, String> {
    unsafe {
        let uniform_buf = new_buffer_with_length(device, size_of::<FrameUniforms>());
        let light_buf = new_buffer_with_length(device, MAX_POINT_LIGHTS * size_of::<PointLight>());
        let instance_buf = new_buffer_with_length(device, instance_cap * size_of::<GpuInstance>());
        let hud_buf = new_buffer_with_length(device, hud_cap * size_of::<HudQuad>());
        if uniform_buf.is_null()
            || light_buf.is_null()
            || instance_buf.is_null()
            || hud_buf.is_null()
        {
            release(uniform_buf);
            release(light_buf);
            release(instance_buf);
            release(hud_buf);
            return Err("failed to allocate Metal ring buffers".to_string());
        }
        Ok(FrameSlot {
            uniform_buf,
            light_buf,
            instance_buf,
            instance_cap,
            hud_buf,
            hud_cap,
            in_flight_cmd: NIL,
        })
    }
}

unsafe fn make_depth_only_rpd(depth_tex: Id, clear_depth: f64) -> Id {
    unsafe {
        let rpd = msg_id(
            cls(c"MTLRenderPassDescriptor"),
            sel(c"renderPassDescriptor"),
        );
        let da = msg_id(rpd, sel(c"depthAttachment"));
        msg_void_id(da, sel(c"setTexture:"), depth_tex);
        msg_void_usize(da, sel(c"setLoadAction:"), MTL_LOAD_CLEAR);
        msg_void_usize(da, sel(c"setStoreAction:"), MTL_STORE_STORE);
        let set_cd: unsafe extern "C" fn(Id, Sel, f64) = transmute(objc_msgSend as *const ());
        set_cd(da, sel(c"setClearDepth:"), clear_depth);
        rpd
    }
}

unsafe fn make_hdr_scene_rpd(hdr_tex: Id, depth_tex: Id) -> Id {
    unsafe {
        let rpd = msg_id(
            cls(c"MTLRenderPassDescriptor"),
            sel(c"renderPassDescriptor"),
        );
        let ca0 = msg_id_usize(
            msg_id(rpd, sel(c"colorAttachments")),
            sel(c"objectAtIndexedSubscript:"),
            0,
        );
        msg_void_id(ca0, sel(c"setTexture:"), hdr_tex);
        msg_void_usize(ca0, sel(c"setLoadAction:"), MTL_LOAD_CLEAR);
        msg_void_usize(ca0, sel(c"setStoreAction:"), MTL_STORE_STORE);
        let set_cc: unsafe extern "C" fn(Id, Sel, MTLClearColor) =
            transmute(objc_msgSend as *const ());
        set_cc(
            ca0,
            sel(c"setClearColor:"),
            MTLClearColor {
                red: 0.0,
                green: 0.0,
                blue: 0.0,
                alpha: 1.0,
            },
        );

        let da = msg_id(rpd, sel(c"depthAttachment"));
        msg_void_id(da, sel(c"setTexture:"), depth_tex);
        msg_void_usize(da, sel(c"setLoadAction:"), MTL_LOAD_CLEAR);
        msg_void_usize(da, sel(c"setStoreAction:"), MTL_STORE_DONT_CARE);
        let set_cd: unsafe extern "C" fn(Id, Sel, f64) = transmute(objc_msgSend as *const ());
        // Reversed-Z clears depth to 0.0!
        set_cd(da, sel(c"setClearDepth:"), 0.0);
        rpd
    }
}

unsafe fn make_color_rpd(color_tex: Id, load_action: usize) -> Id {
    unsafe {
        let rpd = msg_id(
            cls(c"MTLRenderPassDescriptor"),
            sel(c"renderPassDescriptor"),
        );
        let ca0 = msg_id_usize(
            msg_id(rpd, sel(c"colorAttachments")),
            sel(c"objectAtIndexedSubscript:"),
            0,
        );
        msg_void_id(ca0, sel(c"setTexture:"), color_tex);
        msg_void_usize(ca0, sel(c"setLoadAction:"), load_action);
        msg_void_usize(ca0, sel(c"setStoreAction:"), MTL_STORE_STORE);
        rpd
    }
}

unsafe fn encode_fullscreen_tex_pass(
    cmd: Id,
    dst_tex: Id,
    load_action: usize,
    pso: Id,
    src_tex: Id,
) -> u32 {
    unsafe {
        let rpd = make_color_rpd(dst_tex, load_action);
        let enc = msg_id_id(cmd, sel(c"renderCommandEncoderWithDescriptor:"), rpd);
        if enc.is_null() {
            return 0;
        }
        msg_void_usize(enc, sel(c"setCullMode:"), MTL_CULL_NONE);
        msg_void_id(enc, sel(c"setRenderPipelineState:"), pso);
        set_fragment_texture(enc, src_tex, 0);
        draw_primitives(enc, 0, 3);
        msg_void(enc, sel(c"endEncoding"));
        1
    }
}

#[inline]
unsafe fn set_depth_bias(enc: Id, bias: f32, slope: f32, clamp_v: f32) {
    let f: unsafe extern "C" fn(Id, Sel, f32, f32, f32) =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe {
        f(
            enc,
            sel(c"setDepthBias:slopeScale:clamp:"),
            bias,
            slope,
            clamp_v,
        )
    };
}

#[inline]
unsafe fn set_vertex_buffer(enc: Id, buf: Id, offset: usize, index: usize) {
    let f: unsafe extern "C" fn(Id, Sel, Id, usize, usize) =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe {
        f(
            enc,
            sel(c"setVertexBuffer:offset:atIndex:"),
            buf,
            offset,
            index,
        )
    };
}

#[inline]
unsafe fn set_fragment_buffer(enc: Id, buf: Id, offset: usize, index: usize) {
    let f: unsafe extern "C" fn(Id, Sel, Id, usize, usize) =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe {
        f(
            enc,
            sel(c"setFragmentBuffer:offset:atIndex:"),
            buf,
            offset,
            index,
        )
    };
}

#[inline]
unsafe fn set_fragment_texture(enc: Id, tex: Id, index: usize) {
    let f: unsafe extern "C" fn(Id, Sel, Id, usize) =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe { f(enc, sel(c"setFragmentTexture:atIndex:"), tex, index) };
}

#[inline]
unsafe fn draw_primitives(enc: Id, start: usize, count: usize) {
    let f: unsafe extern "C" fn(Id, Sel, usize, usize, usize) =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe {
        f(
            enc,
            sel(c"drawPrimitives:vertexStart:vertexCount:"),
            MTL_PRIMITIVE_TRIANGLE,
            start,
            count,
        )
    };
}

#[inline]
unsafe fn draw_primitives_instanced(enc: Id, start: usize, count: usize, instances: usize) {
    let f: unsafe extern "C" fn(Id, Sel, usize, usize, usize, usize) =
        unsafe { transmute(objc_msgSend as *const ()) };
    unsafe {
        f(
            enc,
            sel(c"drawPrimitives:vertexStart:vertexCount:instanceCount:"),
            MTL_PRIMITIVE_TRIANGLE,
            start,
            count,
            instances,
        )
    };
}

#[inline]
unsafe fn draw_mesh_batch(
    enc: Id,
    mesh: &GpuMesh,
    instance_buf: Id,
    start: usize,
    count: usize,
) -> u32 {
    if mesh.vertex_buf.is_null() || mesh.index_buf.is_null() || mesh.index_count == 0 || count == 0
    {
        return 0;
    }
    unsafe {
        set_vertex_buffer(enc, mesh.vertex_buf, 0, 0);
        set_vertex_buffer(enc, instance_buf, start * size_of::<GpuInstance>(), 1);
        let draw_fn: unsafe extern "C" fn(Id, Sel, usize, usize, usize, Id, usize, usize) =
            transmute(objc_msgSend as *const ());
        draw_fn(
            enc,
            sel(c"drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:"),
            MTL_PRIMITIVE_TRIANGLE,
            mesh.index_count,
            MTL_INDEX_TYPE_UINT32,
            mesh.index_buf,
            0,
            count,
        );
    }
    1
}

const _: () = {
    assert!(size_of::<Vertex>() == 48);
    assert!(size_of::<GpuInstance>() == 96);
    assert!(size_of::<FrameUniforms>() == 336);
    assert!(size_of::<PointLight>() == 32);
    assert!(size_of::<HudQuad>() == 64);
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{AltitudeRegime, GamePhase};

    #[test]
    fn offscreen_metal_render_produces_valid_non_blank_png() {
        let mut renderer = MetalRenderer::new(320, 180, true).expect("MetalRenderer::new");
        let map = crate::terrain_math::MapSpec::generate(
            42,
            crate::terrain_math::MapOverrides::default(),
        );
        let meshes = crate::procgen::build_all_meshes(&map);
        renderer.upload_meshes(&meshes);

        let mut snap = SceneSnapshot::default();
        snap.hud.game_phase = GamePhase::Playing;
        snap.hud.show_telemetry = true;
        snap.opaque.push(RenderInstance::new(
            MeshId::Terrain,
            Mat4::from_scale(Vec3::new(120.0, 4.0, 120.0)),
            [0.65, 0.50, 0.35, 1.0],
            [0.05, 0.90, 0.0, 1.0],
            true,
        ));
        snap.opaque.push(RenderInstance::new(
            MeshId::Bunker,
            Mat4::from_scale_rotation_translation(
                Vec3::splat(16.0),
                crate::math::Quat::IDENTITY,
                Vec3::new(0.0, 12.0, -40.0),
            ),
            [0.75, 0.78, 0.82, 1.0],
            [0.45, 0.40, 0.0, 2.0],
            true,
        ));
        snap.additive.push(RenderInstance::new(
            MeshId::CloudPuff,
            Mat4::from_scale_rotation_translation(
                Vec3::new(60.0, 20.0, 60.0),
                crate::math::Quat::IDENTITY,
                Vec3::new(20.0, 85.0, -80.0),
            ),
            [1.0, 0.98, 0.94, 0.85],
            [0.0, 1.0, 0.0, 5.0],
            false,
        ));
        snap.additive.push(RenderInstance::new(
            MeshId::BlasterBolt,
            Mat4::from_scale_rotation_translation(
                Vec3::new(1.5, 1.5, 14.0),
                crate::math::Quat::IDENTITY,
                Vec3::new(-12.0, 28.0, -60.0),
            ),
            [0.2, 0.75, 1.0, 1.0],
            [0.0, 0.2, 3.5, 3.0],
            false,
        ));
        snap.lights.push(PointLight::new(
            Vec3::new(-12.0, 28.0, -60.0),
            80.0,
            [0.2, 0.75, 1.0],
            4.0,
        ));

        let out_path = std::env::temp_dir().join(format!(
            "orbital_front_renderer_smoke_{}.png",
            std::process::id()
        ));
        let stats = renderer
            .render_to_png(&snap, &out_path)
            .expect("offscreen Metal render_to_png");
        assert!(stats.draw_calls >= 6);
        assert_eq!(stats.instances, 4);

        let bytes = std::fs::read(&out_path).expect("read rendered png");
        let _ = std::fs::remove_file(&out_path);
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Verify the rendered framebuffer is genuinely non-blank with sky & geometry variance.
        let non_zero = renderer.readback_buf[..(320 * 180 * 4)]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 10 || px[1] > 10 || px[2] > 10)
            .count();
        assert!(
            non_zero > 320 * 180 / 2,
            "rendered image should be vividly populated, got {non_zero} lit pixels"
        );
    }

    #[test]
    fn offscreen_metal_render_handles_orbit_and_reentry_regimes() {
        let mut renderer = MetalRenderer::new(256, 144, true).expect("MetalRenderer::new");
        let map =
            crate::terrain_math::MapSpec::generate(7, crate::terrain_math::MapOverrides::default());
        let meshes = crate::procgen::build_all_meshes(&map);
        renderer.upload_meshes(&meshes);

        // High orbit with planet sphere + capital cruiser + re-entry intensity
        let mut snap = SceneSnapshot {
            camera_eye: Vec3::new(0.0, 3600.0, 600.0),
            camera_target: Vec3::new(0.0, 3550.0, 0.0),
            camera_altitude: 3600.0,
            reentry_intensity: 0.7,
            speed_factor: 0.6,
            damage_flash: 0.25,
            ..SceneSnapshot::default()
        };
        snap.hud.game_phase = GamePhase::Playing;
        snap.hud.in_ship = true;
        snap.hud.altitude = 3600.0;
        snap.hud.regime = AltitudeRegime::LowOrbit;
        snap.opaque.push(RenderInstance::new(
            MeshId::CapitalCruiserHull,
            Mat4::from_scale_rotation_translation(
                Vec3::new(160.0, 80.0, 400.0),
                crate::math::Quat::IDENTITY,
                Vec3::new(0.0, 3580.0, -200.0),
            ),
            [0.62, 0.66, 0.72, 1.0],
            [0.6, 0.42, 0.0, 4.0],
            false,
        ));
        snap.opaque.push(RenderInstance::new(
            MeshId::PlanetSphere,
            Mat4::from_scale_rotation_translation(
                Vec3::splat(12000.0),
                crate::math::Quat::IDENTITY,
                Vec3::new(0.0, -12060.0, 0.0),
            ),
            [1.0, 1.0, 1.0, 1.0],
            [0.05, 0.85, 0.0, 6.0],
            false,
        ));

        let stats = renderer.render_frame(&snap);
        assert!(stats.draw_calls >= 6);
        assert_eq!(stats.instances, 2);
    }

    fn make_test_uv_sphere(rings: u32, segs: u32) -> MeshData {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for r in 0..=rings {
            let v = (r as f32) / (rings as f32);
            let phi = v * core::f32::consts::PI;
            let (sp, cp) = phi.sin_cos();
            for s in 0..=segs {
                let u = (s as f32) / (segs as f32);
                let theta = u * core::f32::consts::TAU;
                let (st, ct) = theta.sin_cos();
                let n = [sp * ct, cp, sp * st];
                vertices.push(Vertex::new(n, n, [u, v], [1.0, 1.0, 1.0, 1.0]));
            }
        }
        let stride = segs + 1;
        for r in 0..rings {
            for s in 0..segs {
                let a = r * stride + s;
                let b = a + stride;
                indices.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
            }
        }
        MeshData { vertices, indices }
    }

    #[test]
    fn offscreen_metal_render_verifies_all_detail_ids_and_hud_elements() {
        let dump_dir = std::env::var_os("RENDERER_DUMP_DIR").map(std::path::PathBuf::from);
        let (w, h) = if dump_dir.is_some() {
            (1280, 720)
        } else {
            (320, 180)
        };
        let mut renderer = MetalRenderer::new(w, h, true).expect("MetalRenderer::new");
        let map = crate::terrain_math::MapSpec::generate(
            42,
            crate::terrain_math::MapOverrides::default(),
        );
        let mut meshes = crate::procgen::build_all_meshes(&map);
        let sphere = make_test_uv_sphere(20, 32);
        for (id, data) in &mut meshes {
            if matches!(
                id,
                MeshId::PlanetSphere
                    | MeshId::CloudPuff
                    | MeshId::ShieldDome
                    | MeshId::ExplosionSphere
            ) {
                *data = sphere.clone();
            }
        }
        renderer.upload_meshes(&meshes);

        // Shot A: Ground combat + shadows + bloom + full infantry HUD + radar + kill feed
        let mut ground = SceneSnapshot {
            camera_eye: Vec3::new(0.0, 26.0, 95.0),
            camera_target: Vec3::new(0.0, 14.0, 0.0),
            camera_altitude: 26.0,
            time: 3.2,
            ..SceneSnapshot::default()
        };
        ground.hud.game_phase = GamePhase::Playing;
        ground.hud.vanguard_tickets = 134;
        ground.hud.dominion_tickets = 119;
        ground.hud.player_health = 82.0;
        ground.hud.player_shield = 30.0;
        ground.hud.weapon_heat = 0.42;
        ground.hud.hit_marker = 0.9;
        ground.hud.interact_prompt = Some("[E] BOARD VANGUARD INTERCEPTOR".to_string());
        ground.hud.command_posts = vec![
            crate::types::CommandPostHud {
                id: 0,
                name: "VANGUARD BASE",
                world_pos: Vec3::new(-90.0, 4.0, -40.0),
                screen_pos: Some(Vec3::new(0.24, 0.46, 0.2)),
                owner: crate::types::Faction::Vanguard,
                capture_progress: 1.0,
                contested: false,
            },
            crate::types::CommandPostHud {
                id: 2,
                name: "CENTRAL CITADEL",
                world_pos: Vec3::new(0.0, 12.0, -20.0),
                screen_pos: Some(Vec3::new(0.50, 0.36, 0.2)),
                owner: crate::types::Faction::Neutral,
                capture_progress: 0.2,
                contested: true,
            },
            crate::types::CommandPostHud {
                id: 4,
                name: "DOMINION GARRISON",
                world_pos: Vec3::new(110.0, 8.0, -60.0),
                screen_pos: Some(Vec3::new(0.76, 0.44, 0.2)),
                owner: crate::types::Faction::Dominion,
                capture_progress: -1.0,
                contested: false,
            },
        ];
        ground.hud.radar_blips = vec![
            crate::types::RadarBlip {
                rel_x: 0.0,
                rel_z: -115.0,
                rel_y: 0.0,
                faction: crate::types::Faction::Neutral,
                kind: crate::types::RadarBlipKind::CommandPost,
            },
            crate::types::RadarBlip {
                rel_x: 65.0,
                rel_z: -140.0,
                rel_y: 0.0,
                faction: crate::types::Faction::Dominion,
                kind: crate::types::RadarBlipKind::Infantry,
            },
            crate::types::RadarBlip {
                rel_x: -75.0,
                rel_z: -95.0,
                rel_y: 120.0,
                faction: crate::types::Faction::Vanguard,
                kind: crate::types::RadarBlipKind::Starfighter,
            },
        ];
        ground.hud.kill_feed.push(crate::types::KillFeedEntry {
            text: "VANGUARD TROOPER ELIMINATED DOMINION HEAVY".to_string(),
            faction: crate::types::Faction::Vanguard,
            age_sec: 0.8,
        });
        ground.opaque.push(RenderInstance::new(
            MeshId::Terrain,
            Mat4::from_scale_rotation_translation(
                Vec3::new(900.0, 2.0, 900.0),
                crate::math::Quat::IDENTITY,
                Vec3::new(0.0, -1.0, 0.0),
            ),
            [0.72, 0.54, 0.38, 1.0],
            [0.05, 0.90, 0.0, 1.0],
            true,
        ));
        ground.opaque.push(RenderInstance::new(
            MeshId::Bunker,
            Mat4::from_scale_rotation_translation(
                Vec3::new(26.0, 14.0, 20.0),
                crate::math::Quat::IDENTITY,
                Vec3::new(-28.0, 7.0, -10.0),
            ),
            [0.72, 0.76, 0.80, 1.0],
            [0.45, 0.42, 0.0, 2.0],
            true,
        ));
        ground.opaque.push(RenderInstance::new(
            MeshId::Tower,
            Mat4::from_scale_rotation_translation(
                Vec3::new(14.0, 34.0, 14.0),
                crate::math::Quat::IDENTITY,
                Vec3::new(34.0, 17.0, -25.0),
            ),
            [0.64, 0.68, 0.74, 1.0],
            [0.50, 0.38, 0.0, 2.0],
            true,
        ));
        ground.additive.push(RenderInstance::new(
            MeshId::CommandPostBeacon,
            Mat4::from_scale_rotation_translation(
                Vec3::new(2.2, 160.0, 2.2),
                crate::math::Quat::IDENTITY,
                Vec3::new(0.0, 80.0, -20.0),
            ),
            [0.22, 0.68, 1.0, 0.85],
            [0.0, 0.2, 3.2, 3.0],
            false,
        ));
        ground.additive.push(RenderInstance::new(
            MeshId::BlasterBolt,
            Mat4::from_scale_rotation_translation(
                Vec3::new(0.8, 0.8, 16.0),
                crate::math::Quat::from_rotation_y(0.4),
                Vec3::new(-6.0, 12.0, 22.0),
            ),
            [1.0, 0.24, 0.18, 1.0],
            [0.0, 0.2, 4.5, 3.0],
            false,
        ));
        ground.additive.push(RenderInstance::new(
            MeshId::CloudPuff,
            Mat4::from_scale_rotation_translation(
                Vec3::new(110.0, 32.0, 90.0),
                crate::math::Quat::IDENTITY,
                Vec3::new(-120.0, 190.0, -340.0),
            ),
            [1.0, 0.98, 0.95, 0.92],
            [0.0, 1.0, 0.0, 5.0],
            false,
        ));
        ground.lights.push(PointLight::new(
            Vec3::new(-6.0, 12.0, 22.0),
            70.0,
            [1.0, 0.28, 0.18],
            5.0,
        ));

        // Shot B: Low Orbit space battle + PlanetSphere + Capital Cruiser + Flight HUD + Re-entry + F3
        let mut orbit = SceneSnapshot {
            camera_eye: Vec3::new(0.0, 3680.0, 720.0),
            camera_target: Vec3::new(0.0, 3380.0, -300.0),
            camera_altitude: 3680.0,
            sun_dir: Vec3::new(0.45, 0.35, -0.82).normalize(),
            time: 8.5,
            reentry_intensity: 0.45,
            speed_factor: 0.65,
            ..SceneSnapshot::default()
        };
        orbit.hud.game_phase = GamePhase::Playing;
        orbit.hud.in_ship = true;
        orbit.hud.speed = 315.0;
        orbit.hud.altitude = 3680.0;
        orbit.hud.regime = AltitudeRegime::LowOrbit;
        orbit.hud.boost = 0.74;
        orbit.hud.missile_lock = 0.96;
        orbit.hud.target_screen_pos = Some(crate::math::Vec2::new(0.56, 0.42));
        orbit.hud.lead_pip_screen_pos = Some(crate::math::Vec2::new(0.60, 0.40));
        orbit.hud.show_telemetry = true;
        orbit.hud.telemetry_snapshot = crate::types::TelemetrySnapshot {
            fps: 120.0,
            frame_ms: 3.4,
            p50_ms: 3.2,
            p95_ms: 4.1,
            p99_ms: 4.8,
            sim_ms: 0.7,
            render_ms: 2.5,
            draw_calls: 24,
            instances: 860,
            altitude_m: 3680.0,
            regime: AltitudeRegime::LowOrbit,
            player_pos: orbit.camera_eye,
        };
        orbit.opaque.push(RenderInstance::new(
            MeshId::CapitalCruiserHull,
            Mat4::from_scale_rotation_translation(
                Vec3::new(150.0, 70.0, 390.0),
                crate::math::Quat::from_rotation_y(0.55),
                Vec3::new(180.0, 3620.0, -180.0),
            ),
            [0.58, 0.62, 0.68, 1.0],
            [0.65, 0.40, 0.0, 4.0],
            false,
        ));
        orbit.opaque.push(RenderInstance::new(
            MeshId::PlanetSphere,
            Mat4::from_scale_rotation_translation(
                Vec3::splat(12000.0),
                crate::math::Quat::IDENTITY,
                Vec3::new(0.0, -12060.0, 0.0),
            ),
            [1.0, 1.0, 1.0, 1.0],
            [0.05, 0.85, 0.0, 6.0],
            false,
        ));
        orbit.additive.push(RenderInstance::new(
            MeshId::ShieldDome,
            Mat4::from_scale_rotation_translation(
                Vec3::splat(55.0),
                crate::math::Quat::IDENTITY,
                Vec3::new(180.0, 3675.0, -180.0),
            ),
            [1.0, 0.28, 0.24, 0.75],
            [0.0, 0.2, 2.5, 3.0],
            false,
        ));

        let dir = dump_dir.clone().unwrap_or_else(std::env::temp_dir);
        let p_ground = dir.join("verify_ground_combat.png");
        let p_orbit = dir.join("verify_orbital_space.png");
        renderer
            .render_to_png(&ground, &p_ground)
            .expect("ground png");
        renderer.render_to_png(&orbit, &p_orbit).expect("orbit png");
        if dump_dir.is_none() {
            let _ = std::fs::remove_file(&p_ground);
            let _ = std::fs::remove_file(&p_orbit);
        }
    }
}
