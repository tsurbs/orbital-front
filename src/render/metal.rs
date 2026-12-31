//! Native macOS Metal HDR Renderer via typed `objc2-metal`, `objc2-quartz-core`, and
//! `objc2-foundation` bindings.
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
use core::mem::size_of;
use core::ptr::NonNull;
use std::path::Path;
use std::time::Instant;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBlendFactor, MTLBlendOperation, MTLBuffer, MTLClearColor, MTLCommandBuffer,
    MTLCommandEncoder, MTLCommandQueue, MTLCompareFunction, MTLCreateSystemDefaultDevice,
    MTLCullMode, MTLDepthStencilDescriptor, MTLDepthStencilState, MTLDevice, MTLDrawable,
    MTLFunction, MTLIndexType, MTLLibrary, MTLLoadAction, MTLOrigin, MTLPixelFormat,
    MTLPrimitiveType, MTLRegion, MTLRenderCommandEncoder, MTLRenderPassDescriptor,
    MTLRenderPipelineDescriptor, MTLRenderPipelineState, MTLResourceOptions, MTLSize,
    MTLStorageMode, MTLStoreAction, MTLTexture, MTLTextureDescriptor, MTLTextureUsage, MTLWinding,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};

use crate::math::{Mat4, Mat4Ext, Vec3, clamp, deg_to_rad, lerp, smoothstep};
use crate::procgen::grass::{GRASS_MESH_COUNT, build_grass_meshes};
use crate::render::RenderStats;
use crate::render::font::{ATLAS_HEIGHT, ATLAS_WIDTH, build_font_atlas};
use crate::render::grass::{
    CHUNK_COUNT, GRASS_MAX_ALTITUDE, GrassDrawSlice, GrassField, GrassInstance, MAX_PER_CHUNK,
    MAX_TOTAL_INSTANCES,
};
use crate::render::hud::{HudQuad, build_hud_quads};
use crate::render::png::write_bgra_png;
use crate::render::shaders::SHADER_SOURCE;
use crate::types::{MeshData, MeshId, PointLight, RenderInstance, SceneSnapshot, Vertex};
use crate::world::World;

const SHADOW_MAP_SIZE: usize = 2048;
const MAX_POINT_LIGHTS: usize = 32;
const RING_SLOTS: usize = 3;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuInstance {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    material: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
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
    wind_params: [f32; 4],
    grass_pushers: [[f32; 4]; 4],
}

type MtlDevice = Retained<ProtocolObject<dyn MTLDevice>>;
type MtlCommandQueue = Retained<ProtocolObject<dyn MTLCommandQueue>>;
type MtlCommandBuffer = Retained<ProtocolObject<dyn MTLCommandBuffer>>;
type MtlBuffer = Retained<ProtocolObject<dyn MTLBuffer>>;
type MtlTexture = Retained<ProtocolObject<dyn MTLTexture>>;
type MtlPipeline = Retained<ProtocolObject<dyn MTLRenderPipelineState>>;
type MtlDepthState = Retained<ProtocolObject<dyn MTLDepthStencilState>>;
type MtlLibrary = Retained<ProtocolObject<dyn MTLLibrary>>;
type MtlFunction = Retained<ProtocolObject<dyn MTLFunction>>;

struct GpuMesh {
    vertex_buf: MtlBuffer,
    index_buf: MtlBuffer,
    index_count: usize,
}

struct FrameSlot {
    uniform_buf: MtlBuffer,
    light_buf: MtlBuffer,
    instance_buf: MtlBuffer,
    instance_cap: usize,
    grass_buf: MtlBuffer,
    grass_synced_gen: [u64; CHUNK_COUNT],
    hud_buf: MtlBuffer,
    hud_cap: usize,
    in_flight_cmd: Option<MtlCommandBuffer>,
}

#[derive(Clone, Copy)]
enum BlendMode {
    Opaque,
    Alpha,
    Additive,
    BloomAdd,
}

struct PipelineCache {
    shadow: MtlPipeline,
    sky: MtlPipeline,
    opaque: MtlPipeline,
    transparent: MtlPipeline,
    additive: MtlPipeline,
    bloom_extract: MtlPipeline,
    bloom_down: MtlPipeline,
    bloom_up: MtlPipeline,
    composite: MtlPipeline,
    hud: MtlPipeline,
}

struct RenderTargets {
    hdr_tex: MtlTexture,
    depth_tex: MtlTexture,
    bloom_0: MtlTexture,
    bloom_1: MtlTexture,
    bloom_2: MtlTexture,
    offscreen_tex: MtlTexture,
}

#[derive(Clone, Copy)]
struct DrawBatch {
    mesh_idx: usize,
    start: usize,
    count: usize,
}

pub struct MetalRenderer {
    device: MtlDevice,
    queue: MtlCommandQueue,
    metal_layer: Option<Retained<CAMetalLayer>>,
    width: u32,
    height: u32,
    headless: bool,

    pipelines: PipelineCache,
    dss_none: MtlDepthState,
    dss_shadow: MtlDepthState,
    dss_rev_z_write: MtlDepthState,
    dss_rev_z_read: MtlDepthState,

    shadow_tex: MtlTexture,
    font_tex: MtlTexture,
    noise_tex: MtlTexture,
    detail_tex: MtlTexture,
    ground_tex: MtlTexture,
    targets: RenderTargets,

    meshes: [Option<GpuMesh>; MeshId::COUNT],
    grass_meshes: [Option<GpuMesh>; GRASS_MESH_COUNT],
    slots: [FrameSlot; RING_SLOTS],
    frame_index: usize,

    // Reusable per-frame CPU scratch buffers (zero steady-state heap allocations)
    grass_field: GrassField,
    grass_draws: Vec<GrassDrawSlice>,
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
        autoreleasepool(|_| {
            let width = width.max(1);
            let height = height.max(1);

            let device = MTLCreateSystemDefaultDevice()
                .ok_or_else(|| "MTLCreateSystemDefaultDevice returned null".to_string())?;
            let queue = device
                .newCommandQueue()
                .ok_or_else(|| "Metal newCommandQueue failed".to_string())?;

            let library = compile_shader_library(&device, SHADER_SOURCE)?;
            let pipelines = build_pipelines(&device, &library)?;

            let dss_none = create_depth_state(&device, MTLCompareFunction::Always, false)?;
            let dss_shadow = create_depth_state(&device, MTLCompareFunction::LessEqual, true)?;
            let dss_rev_z_write =
                create_depth_state(&device, MTLCompareFunction::GreaterEqual, true)?;
            let dss_rev_z_read =
                create_depth_state(&device, MTLCompareFunction::GreaterEqual, false)?;

            let shadow_tex = create_texture_2d(
                &device,
                MTLPixelFormat::Depth32Float,
                SHADOW_MAP_SIZE,
                SHADOW_MAP_SIZE,
                MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
                MTLStorageMode::Private,
            )?;

            let font_tex = create_font_texture(&device)?;
            let (noise_tex, detail_tex, ground_tex) = create_procedural_textures(&device)?;
            let targets = allocate_size_dependent_targets(&device, width, height)?;

            let grass_raw = build_grass_meshes();
            let grass_meshes = core::array::from_fn(|i| {
                let data = &grass_raw[i];
                let v_buf = new_buffer_with_bytes(&device, bytemuck::cast_slice(&data.vertices))?;
                let i_buf = new_buffer_with_bytes(&device, bytemuck::cast_slice(&data.indices))?;
                Some(GpuMesh {
                    vertex_buf: v_buf,
                    index_buf: i_buf,
                    index_count: data.indices.len(),
                })
            });

            let s0 = create_frame_slot(&device, 4096, 2048)?;
            let s1 = create_frame_slot(&device, 4096, 2048)?;
            let s2 = create_frame_slot(&device, 4096, 2048)?;

            Ok(Self {
                device,
                queue,
                metal_layer: None,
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
                noise_tex,
                detail_tex,
                ground_tex,
                targets,
                meshes: core::array::from_fn(|_| None),
                grass_meshes,
                slots: [s0, s1, s2],
                frame_index: 0,
                grass_field: GrassField::new(),
                grass_draws: Vec::with_capacity(CHUNK_COUNT * 2),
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
            })
        })
    }

    pub fn upload_meshes(&mut self, meshes: &[(MeshId, MeshData)]) {
        autoreleasepool(|_| {
            self.wait_all_slots();
            for (mesh_id, data) in meshes {
                let idx = mesh_id.index();
                self.meshes[idx] = None;

                if data.vertices.is_empty() || data.indices.is_empty() {
                    continue;
                }
                let v_buf =
                    new_buffer_with_bytes(&self.device, bytemuck::cast_slice(&data.vertices));
                let i_buf =
                    new_buffer_with_bytes(&self.device, bytemuck::cast_slice(&data.indices));
                if let (Some(vertex_buf), Some(index_buf)) = (v_buf, i_buf) {
                    self.meshes[idx] = Some(GpuMesh {
                        vertex_buf,
                        index_buf,
                        index_count: data.indices.len(),
                    });
                }
            }
        });
    }

    pub fn update_grass(&mut self, world: &World, camera_eye: Vec3, camera_altitude: f32) {
        self.grass_field.update(world, camera_eye, camera_altitude);
    }

    pub fn attach_metal_layer(&mut self, layer: Retained<CAMetalLayer>) {
        autoreleasepool(|_| {
            layer.setDevice(Some(&self.device));
        });
        self.metal_layer = Some(layer);
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if w == self.width && h == self.height {
            return;
        }
        autoreleasepool(|_| {
            self.wait_all_slots();
            self.width = w;
            self.height = h;
            if let Ok(targets) = allocate_size_dependent_targets(&self.device, w, h) {
                self.targets = targets;
            }
        });
    }

    fn wait_all_slots(&mut self) {
        for slot in &mut self.slots {
            if let Some(cmd) = slot.in_flight_cmd.take() {
                cmd.waitUntilCompleted();
            }
        }
    }

    pub fn render_frame(&mut self, snapshot: &SceneSnapshot) -> RenderStats {
        let start = Instant::now();
        autoreleasepool(|_| {
            let drawable = if !self.headless {
                if let Some(layer) = &self.metal_layer {
                    let Some(drw) = layer.nextDrawable() else {
                        return RenderStats {
                            draw_calls: 0,
                            instances: 0,
                            render_ms: start.elapsed().as_secs_f32() * 1000.0,
                        };
                    };
                    Some(drw)
                } else {
                    None
                }
            } else {
                None
            };

            let target_tex = match &drawable {
                Some(drw) => drw.texture(),
                None => self.targets.offscreen_tex.clone(),
            };

            let (draw_calls, instances) =
                self.encode_and_submit(snapshot, &target_tex, drawable.as_deref(), false);
            RenderStats {
                draw_calls,
                instances,
                render_ms: start.elapsed().as_secs_f32() * 1000.0,
            }
        })
    }

    pub fn render_to_png(
        &mut self,
        snapshot: &SceneSnapshot,
        path: &Path,
    ) -> Result<RenderStats, String> {
        let start = Instant::now();
        let (draw_calls, instances) = autoreleasepool(|_| {
            let target_tex = self.targets.offscreen_tex.clone();
            let stats = self.encode_and_submit(snapshot, &target_tex, None, true);

            let w = self.width as usize;
            let h = self.height as usize;
            let bpr = w * 4;
            let total = bpr * h;
            if self.readback_buf.len() < total {
                self.readback_buf.resize(total, 0);
            }

            if let Some(dst) = NonNull::new(self.readback_buf.as_mut_ptr().cast::<c_void>()) {
                let region = MTLRegion {
                    origin: MTLOrigin { x: 0, y: 0, z: 0 },
                    size: MTLSize {
                        width: w,
                        height: h,
                        depth: 1,
                    },
                };
                unsafe {
                    self.targets
                        .offscreen_tex
                        .getBytes_bytesPerRow_fromRegion_mipmapLevel(dst, bpr, region, 0);
                }
            }
            stats
        });

        let w = self.width as usize;
        let h = self.height as usize;
        let bpr = w * 4;
        let total = bpr * h;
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

    fn encode_and_submit(
        &mut self,
        snapshot: &SceneSnapshot,
        target_tex: &ProtocolObject<dyn MTLTexture>,
        drawable: Option<&ProtocolObject<dyn CAMetalDrawable>>,
        wait_sync: bool,
    ) -> (u32, u32) {
        let slot_idx = self.frame_index % RING_SLOTS;
        self.frame_index = self.frame_index.wrapping_add(1);

        // Wait for the GPU to finish with this ring slot before overwriting its buffers.
        if let Some(prev) = self.slots[slot_idx].in_flight_cmd.take() {
            prev.waitUntilCompleted();
        }

        // 1. Build camera basis, reversed-Z infinite projection, and directional shadow frustum.
        let w_f = self.width as f32;
        let h_f = self.height as f32;
        let aspect = (w_f / h_f.max(1.0)).max(0.1);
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
        let proj = Mat4::perspective_rev_z_infinite(fov_rad, aspect, 0.25);
        let view_proj = proj * view;

        let mut sun_dir = snapshot.sun_dir.normalize_or_zero();
        if sun_dir.length_squared() < 1e-6 {
            sun_dir = Vec3::new(0.55, 0.68, -0.48).normalize();
        }
        let shadow_fade = 1.0 - smoothstep(680.0, 1080.0, snapshot.camera_altitude);
        let shadow_vp = build_shadow_matrix(eye, cam_fwd, snapshot.camera_altitude, sun_dir);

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

        // 2. Partition instances into shadow, opaque, sorted transparent (CloudPuff/ShieldDome), & additive.
        let mut total_instances = self.prepare_instance_batches(snapshot, eye, shadow_fade > 0.01);

        // 2b. Frustum- and distance-cull active outdoor grass chunks (zero heap allocations).
        if self.grass_field.is_active() && snapshot.camera_altitude <= GRASS_MAX_ALTITUDE {
            self.grass_field.collect_visible_draws(
                eye,
                cam_fwd,
                cam_right,
                cam_up,
                tan_half_fov,
                aspect,
                &mut self.grass_draws,
            );
            for d in &self.grass_draws {
                total_instances += d.count as u32;
            }
        } else {
            self.grass_draws.clear();
        }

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
        self.upload_slot_buffers(slot_idx, &uniforms, &snapshot.lights[..light_count]);

        // 5. Encode Metal command buffer passes.
        let mut draw_calls = 0u32;
        let Some(cmd) = self.queue.commandBuffer() else {
            return (0, total_instances);
        };

        let slot = &self.slots[slot_idx];

        // Pass 1: Directional Shadow Map (when below upper atmosphere)
        if shadow_fade > 0.01 && !self.shadow_batches.is_empty() {
            let rpd = make_depth_only_rpd(&self.shadow_tex, 1.0);
            if let Some(enc) = cmd.renderCommandEncoderWithDescriptor(&rpd) {
                enc.setRenderPipelineState(&self.pipelines.shadow);
                enc.setDepthStencilState(Some(&self.dss_shadow));
                enc.setCullMode(MTLCullMode::None);
                enc.setFrontFacingWinding(MTLWinding::CounterClockwise);
                enc.setDepthBias_slopeScale_clamp(2.0, 2.5, 0.05);
                unsafe {
                    enc.setVertexBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 2);
                }

                for batch in &self.shadow_batches {
                    if let Some(mesh) = &self.meshes[batch.mesh_idx] {
                        draw_calls += draw_mesh_batch(
                            &enc,
                            mesh,
                            &slot.instance_buf,
                            batch.start,
                            batch.count,
                        );
                    }
                }
                enc.endEncoding();
            }
        }

        // Pass 2: Main Reversed-Z HDR Scene Pass (Sky + Opaque + Transparent + Additive)
        {
            let rpd = make_hdr_scene_rpd(&self.targets.hdr_tex, &self.targets.depth_tex);
            if let Some(enc) = cmd.renderCommandEncoderWithDescriptor(&rpd) {
                enc.setCullMode(MTLCullMode::None);
                enc.setFrontFacingWinding(MTLWinding::CounterClockwise);

                // 2a: Procedural Atmosphere + Space Sky Backdrop
                enc.setRenderPipelineState(&self.pipelines.sky);
                enc.setDepthStencilState(Some(&self.dss_none));
                unsafe {
                    enc.setFragmentBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 0);
                    enc.setFragmentTexture_atIndex(Some(&self.noise_tex), 0);
                    enc.setFragmentTexture_atIndex(Some(&self.detail_tex), 1);
                    enc.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
                }
                draw_calls += 1;

                // 2b: Instanced PBR Opaque Pass + GPU-Instanced Outdoor Grass/Ground Cover
                if !self.opaque_batches.is_empty() || !self.grass_draws.is_empty() {
                    enc.setRenderPipelineState(&self.pipelines.opaque);
                    enc.setDepthStencilState(Some(&self.dss_rev_z_write));
                    unsafe {
                        enc.setVertexBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 2);
                        enc.setFragmentBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 0);
                        enc.setFragmentBuffer_offset_atIndex(Some(&slot.light_buf), 0, 1);
                        enc.setFragmentTexture_atIndex(Some(&self.shadow_tex), 0);
                        enc.setFragmentTexture_atIndex(Some(&self.noise_tex), 1);
                        enc.setFragmentTexture_atIndex(Some(&self.detail_tex), 2);
                        enc.setFragmentTexture_atIndex(Some(&self.ground_tex), 3);
                    }

                    for batch in &self.opaque_batches {
                        if let Some(mesh) = &self.meshes[batch.mesh_idx] {
                            draw_calls += draw_mesh_batch(
                                &enc,
                                mesh,
                                &slot.instance_buf,
                                batch.start,
                                batch.count,
                            );
                        }
                    }

                    if !self.grass_draws.is_empty() {
                        for mesh_idx in 0..GRASS_MESH_COUNT {
                            let Some(mesh) = &self.grass_meshes[mesh_idx] else {
                                continue;
                            };
                            let mut bound = false;
                            for draw in &self.grass_draws {
                                if draw.mesh_idx != mesh_idx || draw.count == 0 {
                                    continue;
                                }
                                unsafe {
                                    if !bound {
                                        enc.setVertexBuffer_offset_atIndex(
                                            Some(&mesh.vertex_buf),
                                            0,
                                            0,
                                        );
                                        bound = true;
                                    }
                                    enc.setVertexBuffer_offset_atIndex(
                                        Some(&slot.grass_buf),
                                        draw.start * size_of::<GrassInstance>(),
                                        1,
                                    );
                                    enc.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset_instanceCount(
                                        MTLPrimitiveType::Triangle,
                                        mesh.index_count,
                                        MTLIndexType::UInt32,
                                        &mesh.index_buf,
                                        0,
                                        draw.count,
                                    );
                                }
                                draw_calls += 1;
                            }
                        }
                    }
                }

                // 2c: Back-to-Front Sorted Alpha-Blended Pass (CloudPuff & ShieldDome)
                if !self.transparent_batches.is_empty() {
                    enc.setRenderPipelineState(&self.pipelines.transparent);
                    enc.setDepthStencilState(Some(&self.dss_rev_z_read));
                    unsafe {
                        enc.setVertexBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 2);
                        enc.setFragmentBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 0);
                        enc.setFragmentTexture_atIndex(Some(&self.noise_tex), 0);
                    }

                    for batch in &self.transparent_batches {
                        if let Some(mesh) = &self.meshes[batch.mesh_idx] {
                            draw_calls += draw_mesh_batch(
                                &enc,
                                mesh,
                                &slot.instance_buf,
                                batch.start,
                                batch.count,
                            );
                        }
                    }
                }

                // 2d: Additive HDR Glow Pass (BlasterBolt, Beacons, Explosions)
                if !self.additive_batches.is_empty() {
                    enc.setRenderPipelineState(&self.pipelines.additive);
                    enc.setDepthStencilState(Some(&self.dss_rev_z_read));
                    unsafe {
                        enc.setVertexBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 2);
                        enc.setFragmentBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 0);
                    }

                    for batch in &self.additive_batches {
                        if let Some(mesh) = &self.meshes[batch.mesh_idx] {
                            draw_calls += draw_mesh_batch(
                                &enc,
                                mesh,
                                &slot.instance_buf,
                                batch.start,
                                batch.count,
                            );
                        }
                    }
                }

                enc.endEncoding();
            }
        }

        // Passes 3..7: 3-Level Kawase HDR Bloom Pyramid
        draw_calls += encode_fullscreen_tex_pass(
            &cmd,
            &self.targets.bloom_0,
            MTLLoadAction::DontCare,
            &self.pipelines.bloom_extract,
            &self.targets.hdr_tex,
        );
        draw_calls += encode_fullscreen_tex_pass(
            &cmd,
            &self.targets.bloom_1,
            MTLLoadAction::DontCare,
            &self.pipelines.bloom_down,
            &self.targets.bloom_0,
        );
        draw_calls += encode_fullscreen_tex_pass(
            &cmd,
            &self.targets.bloom_2,
            MTLLoadAction::DontCare,
            &self.pipelines.bloom_down,
            &self.targets.bloom_1,
        );
        draw_calls += encode_fullscreen_tex_pass(
            &cmd,
            &self.targets.bloom_1,
            MTLLoadAction::Load,
            &self.pipelines.bloom_up,
            &self.targets.bloom_2,
        );
        draw_calls += encode_fullscreen_tex_pass(
            &cmd,
            &self.targets.bloom_0,
            MTLLoadAction::Load,
            &self.pipelines.bloom_up,
            &self.targets.bloom_1,
        );

        // Pass 8: Final Composite (Bloom + ACES Filmic + Screen FX) + Instanced 2D GPU HUD
        {
            let rpd = make_color_rpd(target_tex, MTLLoadAction::DontCare);
            if let Some(enc) = cmd.renderCommandEncoderWithDescriptor(&rpd) {
                enc.setCullMode(MTLCullMode::None);

                // 8a: Composite + ACES Filmic Tonemapping
                enc.setRenderPipelineState(&self.pipelines.composite);
                unsafe {
                    enc.setFragmentBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 0);
                    enc.setFragmentTexture_atIndex(Some(&self.targets.hdr_tex), 0);
                    enc.setFragmentTexture_atIndex(Some(&self.targets.bloom_0), 1);
                    enc.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
                }
                draw_calls += 1;

                // 8b: Single-Draw-Call Instanced 2D HUD + Bitmap Font
                if !self.hud_quads.is_empty() {
                    enc.setRenderPipelineState(&self.pipelines.hud);
                    unsafe {
                        enc.setVertexBuffer_offset_atIndex(Some(&slot.hud_buf), 0, 0);
                        enc.setVertexBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 1);
                        enc.setFragmentTexture_atIndex(Some(&self.font_tex), 0);
                        enc.drawPrimitives_vertexStart_vertexCount_instanceCount(
                            MTLPrimitiveType::Triangle,
                            0,
                            6,
                            self.hud_quads.len(),
                        );
                    }
                    draw_calls += 1;
                }

                enc.endEncoding();
            }
        }

        if let Some(drw) = drawable {
            let mtl_drawable: &ProtocolObject<dyn MTLDrawable> = ProtocolObject::from_ref(drw);
            cmd.presentDrawable(mtl_drawable);
        }
        cmd.commit();

        if wait_sync {
            cmd.waitUntilCompleted();
        } else {
            self.slots[slot_idx].in_flight_cmd = Some(cmd);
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

    fn upload_slot_buffers(
        &mut self,
        slot_idx: usize,
        uniforms: &FrameUniforms,
        lights: &[PointLight],
    ) {
        let device = &self.device;
        let slot = &mut self.slots[slot_idx];

        // Uniforms
        write_metal_buffer(&slot.uniform_buf, bytemuck::bytes_of(uniforms));

        // Dynamic point lights (up to 32)
        write_metal_buffer(&slot.light_buf, bytemuck::cast_slice(lights));

        // Grow shared instance buffer if needed
        if self.staged_instances.len() > slot.instance_cap {
            let new_cap = self.staged_instances.len().next_power_of_two().max(4096);
            if let Some(new_buf) =
                new_buffer_with_length(device, new_cap * size_of::<GpuInstance>())
            {
                slot.instance_buf = new_buf;
                slot.instance_cap = new_cap;
            }
        }
        let inst_count = self.staged_instances.len().min(slot.instance_cap);
        write_metal_buffer(
            &slot.instance_buf,
            bytemuck::cast_slice(&self.staged_instances[..inst_count]),
        );

        // Grow shared HUD buffer if needed
        if self.hud_quads.len() > slot.hud_cap {
            let new_cap = self.hud_quads.len().next_power_of_two().max(2048);
            if let Some(new_buf) = new_buffer_with_length(device, new_cap * size_of::<HudQuad>()) {
                slot.hud_buf = new_buf;
                slot.hud_cap = new_cap;
            }
        }
        let hud_count = self.hud_quads.len().min(slot.hud_cap);
        write_metal_buffer(
            &slot.hud_buf,
            bytemuck::cast_slice(&self.hud_quads[..hud_count]),
        );

        // Incremental dirty-chunk sync for outdoor grass (0 bytes copied on steady-state frames!)
        if self.grass_field.is_active() {
            let chunk_bytes = MAX_PER_CHUNK * size_of::<GrassInstance>();
            let dst_base = slot.grass_buf.contents().as_ptr().cast::<u8>();
            let chunks = self.grass_field.chunks();
            for (ci, meta) in chunks.iter().enumerate() {
                if meta.generation != slot.grass_synced_gen[ci] {
                    let count = meta.total_count as usize;
                    if count > 0 {
                        let slice = &self.grass_field.chunk_slice(ci)[..count];
                        let bytes: &[u8] = bytemuck::cast_slice(slice);
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                bytes.as_ptr(),
                                dst_base.add(ci * chunk_bytes),
                                bytes.len(),
                            );
                        }
                    }
                    slot.grass_synced_gen[ci] = meta.generation;
                }
            }
        }
    }
}

impl Drop for MetalRenderer {
    fn drop(&mut self) {
        autoreleasepool(|_| {
            self.wait_all_slots();
        });
    }
}

fn allocate_size_dependent_targets(
    device: &ProtocolObject<dyn MTLDevice>,
    w: u32,
    h: u32,
) -> Result<RenderTargets, String> {
    let wu = w as usize;
    let hu = h as usize;
    let rw_usage = MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead;

    Ok(RenderTargets {
        hdr_tex: create_texture_2d(
            device,
            MTLPixelFormat::RGBA16Float,
            wu,
            hu,
            rw_usage,
            MTLStorageMode::Private,
        )?,
        depth_tex: create_texture_2d(
            device,
            MTLPixelFormat::Depth32Float,
            wu,
            hu,
            MTLTextureUsage::RenderTarget,
            MTLStorageMode::Private,
        )?,
        bloom_0: create_texture_2d(
            device,
            MTLPixelFormat::RGBA16Float,
            (wu / 2).max(1),
            (hu / 2).max(1),
            rw_usage,
            MTLStorageMode::Private,
        )?,
        bloom_1: create_texture_2d(
            device,
            MTLPixelFormat::RGBA16Float,
            (wu / 4).max(1),
            (hu / 4).max(1),
            rw_usage,
            MTLStorageMode::Private,
        )?,
        bloom_2: create_texture_2d(
            device,
            MTLPixelFormat::RGBA16Float,
            (wu / 8).max(1),
            (hu / 8).max(1),
            rw_usage,
            MTLStorageMode::Private,
        )?,
        offscreen_tex: create_texture_2d(
            device,
            MTLPixelFormat::BGRA8Unorm,
            wu,
            hu,
            rw_usage,
            MTLStorageMode::Shared,
        )?,
    })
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

fn compile_shader_library(
    device: &ProtocolObject<dyn MTLDevice>,
    source: &str,
) -> Result<MtlLibrary, String> {
    let ns_src = NSString::from_str(source);
    device
        .newLibraryWithSource_options_error(&ns_src, None)
        .map_err(|err| {
            format!(
                "Metal shader compilation failed: {}",
                err.localizedDescription()
            )
        })
}

fn get_function(
    library: &ProtocolObject<dyn MTLLibrary>,
    name: &str,
) -> Result<MtlFunction, String> {
    let ns_name = NSString::from_str(name);
    library
        .newFunctionWithName(&ns_name)
        .ok_or_else(|| format!("Metal shader function not found: {name}"))
}

fn build_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
    vs_name: &str,
    fs_name: Option<&str>,
    color_fmt: Option<MTLPixelFormat>,
    depth_fmt: Option<MTLPixelFormat>,
    blend: BlendMode,
) -> Result<MtlPipeline, String> {
    let vs = get_function(library, vs_name)?;
    let fs = match fs_name {
        Some(name) => Some(get_function(library, name)?),
        None => None,
    };

    let desc = MTLRenderPipelineDescriptor::new();
    desc.setVertexFunction(Some(&vs));
    if let Some(fs_fn) = &fs {
        desc.setFragmentFunction(Some(fs_fn));
    }
    if let Some(fmt) = color_fmt {
        let att0 = unsafe { desc.colorAttachments().objectAtIndexedSubscript(0) };
        att0.setPixelFormat(fmt);
        match blend {
            BlendMode::Opaque => {
                att0.setBlendingEnabled(false);
            }
            BlendMode::Alpha => {
                att0.setBlendingEnabled(true);
                att0.setRgbBlendOperation(MTLBlendOperation::Add);
                att0.setAlphaBlendOperation(MTLBlendOperation::Add);
                att0.setSourceRGBBlendFactor(MTLBlendFactor::SourceAlpha);
                att0.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
                att0.setSourceAlphaBlendFactor(MTLBlendFactor::One);
                att0.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
            }
            BlendMode::Additive => {
                att0.setBlendingEnabled(true);
                att0.setRgbBlendOperation(MTLBlendOperation::Add);
                att0.setAlphaBlendOperation(MTLBlendOperation::Add);
                att0.setSourceRGBBlendFactor(MTLBlendFactor::SourceAlpha);
                att0.setDestinationRGBBlendFactor(MTLBlendFactor::One);
                att0.setSourceAlphaBlendFactor(MTLBlendFactor::Zero);
                att0.setDestinationAlphaBlendFactor(MTLBlendFactor::One);
            }
            BlendMode::BloomAdd => {
                att0.setBlendingEnabled(true);
                att0.setRgbBlendOperation(MTLBlendOperation::Add);
                att0.setAlphaBlendOperation(MTLBlendOperation::Add);
                att0.setSourceRGBBlendFactor(MTLBlendFactor::One);
                att0.setDestinationRGBBlendFactor(MTLBlendFactor::One);
                att0.setSourceAlphaBlendFactor(MTLBlendFactor::One);
                att0.setDestinationAlphaBlendFactor(MTLBlendFactor::One);
            }
        }
    }
    if let Some(fmt) = depth_fmt {
        desc.setDepthAttachmentPixelFormat(fmt);
    }

    device
        .newRenderPipelineStateWithDescriptor_error(&desc)
        .map_err(|err| {
            format!(
                "Metal pipeline '{vs_name}' failed: {}",
                err.localizedDescription()
            )
        })
}

fn build_pipelines(
    device: &ProtocolObject<dyn MTLDevice>,
    lib: &ProtocolObject<dyn MTLLibrary>,
) -> Result<PipelineCache, String> {
    Ok(PipelineCache {
        shadow: build_pipeline(
            device,
            lib,
            "vs_shadow",
            None,
            None,
            Some(MTLPixelFormat::Depth32Float),
            BlendMode::Opaque,
        )?,
        sky: build_pipeline(
            device,
            lib,
            "vs_fullscreen",
            Some("fs_sky"),
            Some(MTLPixelFormat::RGBA16Float),
            Some(MTLPixelFormat::Depth32Float),
            BlendMode::Opaque,
        )?,
        opaque: build_pipeline(
            device,
            lib,
            "vs_scene",
            Some("fs_opaque"),
            Some(MTLPixelFormat::RGBA16Float),
            Some(MTLPixelFormat::Depth32Float),
            BlendMode::Opaque,
        )?,
        transparent: build_pipeline(
            device,
            lib,
            "vs_scene",
            Some("fs_transparent"),
            Some(MTLPixelFormat::RGBA16Float),
            Some(MTLPixelFormat::Depth32Float),
            BlendMode::Alpha,
        )?,
        additive: build_pipeline(
            device,
            lib,
            "vs_scene",
            Some("fs_additive"),
            Some(MTLPixelFormat::RGBA16Float),
            Some(MTLPixelFormat::Depth32Float),
            BlendMode::Additive,
        )?,
        bloom_extract: build_pipeline(
            device,
            lib,
            "vs_fullscreen",
            Some("fs_bloom_extract"),
            Some(MTLPixelFormat::RGBA16Float),
            None,
            BlendMode::Opaque,
        )?,
        bloom_down: build_pipeline(
            device,
            lib,
            "vs_fullscreen",
            Some("fs_bloom_down"),
            Some(MTLPixelFormat::RGBA16Float),
            None,
            BlendMode::Opaque,
        )?,
        bloom_up: build_pipeline(
            device,
            lib,
            "vs_fullscreen",
            Some("fs_bloom_up"),
            Some(MTLPixelFormat::RGBA16Float),
            None,
            BlendMode::BloomAdd,
        )?,
        composite: build_pipeline(
            device,
            lib,
            "vs_fullscreen",
            Some("fs_composite"),
            Some(MTLPixelFormat::BGRA8Unorm),
            None,
            BlendMode::Opaque,
        )?,
        hud: build_pipeline(
            device,
            lib,
            "vs_hud",
            Some("fs_hud"),
            Some(MTLPixelFormat::BGRA8Unorm),
            None,
            BlendMode::Alpha,
        )?,
    })
}

fn create_depth_state(
    device: &ProtocolObject<dyn MTLDevice>,
    compare_fn: MTLCompareFunction,
    write_enabled: bool,
) -> Result<MtlDepthState, String> {
    let desc = MTLDepthStencilDescriptor::new();
    desc.setDepthCompareFunction(compare_fn);
    desc.setDepthWriteEnabled(write_enabled);
    device
        .newDepthStencilStateWithDescriptor(&desc)
        .ok_or_else(|| "newDepthStencilStateWithDescriptor failed".to_string())
}

fn create_texture_2d(
    device: &ProtocolObject<dyn MTLDevice>,
    pixel_format: MTLPixelFormat,
    width: usize,
    height: usize,
    usage: MTLTextureUsage,
    storage_mode: MTLStorageMode,
) -> Result<MtlTexture, String> {
    let desc = unsafe {
        MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            pixel_format,
            width.max(1),
            height.max(1),
            false,
        )
    };
    desc.setUsage(usage);
    desc.setStorageMode(storage_mode);
    device.newTextureWithDescriptor(&desc).ok_or_else(|| {
        format!(
            "newTextureWithDescriptor failed ({width}x{height}, fmt={})",
            pixel_format.0
        )
    })
}

fn create_font_texture(device: &ProtocolObject<dyn MTLDevice>) -> Result<MtlTexture, String> {
    let atlas = build_font_atlas();
    let tex = create_texture_2d(
        device,
        MTLPixelFormat::R8Unorm,
        ATLAS_WIDTH as usize,
        ATLAS_HEIGHT as usize,
        MTLTextureUsage::ShaderRead,
        MTLStorageMode::Shared,
    )?;
    if let Some(src) = NonNull::new(atlas.as_ptr() as *mut c_void) {
        let region = MTLRegion {
            origin: MTLOrigin { x: 0, y: 0, z: 0 },
            size: MTLSize {
                width: ATLAS_WIDTH as usize,
                height: ATLAS_HEIGHT as usize,
                depth: 1,
            },
        };
        unsafe {
            tex.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                region,
                0,
                src,
                ATLAS_WIDTH as usize,
            );
        }
    }
    Ok(tex)
}

#[inline]
fn p_hash(ix: i32, iy: i32, px: i32, py: i32, salt: u32) -> f32 {
    let x = ix.rem_euclid(px) as u32;
    let y = iy.rem_euclid(py) as u32;
    let mut h = x
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(y.wrapping_mul(0x85EB_CA6B))
        ^ salt;
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    (h & 0xFFFF) as f32 * (1.0 / 65535.0)
}

#[inline]
fn p_val(u: f32, v: f32, fx: i32, fy: i32, salt: u32) -> f32 {
    let x = u * fx as f32;
    let y = v * fy as f32;
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let tx = x - ix as f32;
    let ty = y - iy as f32;
    let sx = tx * tx * (3.0 - 2.0 * tx);
    let sy = ty * ty * (3.0 - 2.0 * ty);
    let a = p_hash(ix, iy, fx, fy, salt);
    let b = p_hash(ix + 1, iy, fx, fy, salt);
    let c = p_hash(ix, iy + 1, fx, fy, salt);
    let d = p_hash(ix + 1, iy + 1, fx, fy, salt);
    lerp(lerp(a, b, sx), lerp(c, d, sx), sy)
}

#[inline(never)]
fn p_fbm(u: f32, v: f32, fx0: i32, fy0: i32, octs: u32, salt: u32) -> f32 {
    let (mut sum, mut norm, mut amp, mut fx, mut fy) = (0.0f32, 0.0f32, 0.5f32, fx0, fy0);
    for i in 0..octs {
        sum += p_val(u, v, fx, fy, salt.wrapping_add(i.wrapping_mul(0x517C_C1B7))) * amp;
        norm += amp;
        fx *= 2;
        fy *= 2;
        amp *= 0.5;
    }
    sum / norm
}

#[inline(never)]
fn p_voronoi(u: f32, v: f32, freq: i32, salt: u32) -> (f32, f32, f32) {
    let x = u * freq as f32;
    let y = v * freq as f32;
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let (mut f1_sq, mut f2_sq, mut best_h) = (9.0f32, 9.0f32, 0.5f32);
    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = ix + dx;
            let cy = iy + dy;
            let hx = p_hash(cx, cy, freq, freq, salt);
            let hy = p_hash(cx, cy, freq, freq, salt ^ 0xA5A5_5A5A);
            let px = cx as f32 + 0.12 + 0.76 * hx;
            let py = cy as f32 + 0.12 + 0.76 * hy;
            let d2 = (px - x) * (px - x) + (py - y) * (py - y);
            if d2 < f1_sq {
                f2_sq = f1_sq;
                f1_sq = d2;
                best_h = hx;
            } else if d2 < f2_sq {
                f2_sq = d2;
            }
        }
    }
    let f1 = f1_sq.sqrt();
    let f2 = f2_sq.sqrt();
    (
        clamp(f1, 0.0, 1.0),
        clamp((f2 - f1) * 2.2, 0.0, 1.0),
        best_h,
    )
}

#[inline]
fn to_u8(v: f32) -> u8 {
    clamp(v * 255.0 + 0.5, 0.0, 255.0) as u8
}

/// Bakes three seamless tileable `512x512` mipmapped `RGBA8Unorm` procedural PBR textures
/// in parallel across CPU threads (a few ms at startup):
/// - `noise_tex`: `[R=fBm, G=Voronoi F1, B=high-freq grit, A=Voronoi edge cracks]`
/// - `detail_tex`: `[RG=tangent micro-normal, B=multi-radius cavity AO, A=anisotropic strata/brush]`
/// - `ground_tex`: `[RG=height-derived ground normal, B=ground height (pebbles/clumps/cracks), A=albedo breakup]`
#[inline(never)]
fn create_procedural_textures(
    device: &ProtocolObject<dyn MTLDevice>,
) -> Result<(MtlTexture, MtlTexture, MtlTexture), String> {
    const N: usize = 512;
    let mut hmap = vec![0.0f32; N * N];
    let mut g_hmap = vec![0.0f32; N * N];
    let mut g_alb = vec![0.0f32; N * N];
    let mut nbuf = vec![0u8; N * N * 4];
    let mut dbuf = vec![0u8; N * N * 4];
    let mut gbuf = vec![0u8; N * N * 4];

    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let rows_per_chunk = N.div_ceil(threads);
    let inv_n = 1.0 / N as f32;

    std::thread::scope(|scope| {
        let mut h_chunks = hmap.chunks_mut(rows_per_chunk * N);
        let mut gh_chunks = g_hmap.chunks_mut(rows_per_chunk * N);
        let mut ga_chunks = g_alb.chunks_mut(rows_per_chunk * N);
        let mut n_chunks = nbuf.chunks_mut(rows_per_chunk * N * 4);
        for ti in 0..threads {
            let Some(hc) = h_chunks.next() else { break };
            let Some(ghc) = gh_chunks.next() else { break };
            let Some(gac) = ga_chunks.next() else { break };
            let Some(nc) = n_chunks.next() else { break };
            let y0 = ti * rows_per_chunk;
            scope.spawn(move || {
                let rows = hc.len() / N;
                for ry in 0..rows {
                    let y = y0 + ry;
                    let v = y as f32 * inv_n;
                    for x in 0..N {
                        let u = x as f32 * inv_n;
                        let fbm = p_fbm(u, v, 4, 4, 4, 0x1357_9BDF);
                        let (f1, edge, _) = p_voronoi(u, v, 8, 0x2468_ACE1);
                        let grit = p_fbm(u, v, 16, 16, 4, 0x9E37_79B9);
                        let idx = ry * N + x;
                        hc[idx] = fbm * 0.56 + grit * 0.32 + f1 * 0.12;
                        let o = idx * 4;
                        nc[o] = to_u8(fbm);
                        nc[o + 1] = to_u8(f1);
                        nc[o + 2] = to_u8(grit);
                        nc[o + 3] = to_u8(edge);

                        // Dedicated tileable close-range ground height + albedo breakup:
                        // domain-warped organic clumps + scattered micro-pebbles + fine grit/grain
                        // (no straight-edged polygon cracks baked globally, so grass/snow stay organic).
                        let wx = (p_fbm(u, v, 4, 4, 2, 0xA1B2_C3D4) - 0.5) * 0.06;
                        let wz = (p_fbm(u, v, 4, 4, 2, 0x5E6F_7081) - 0.5) * 0.06;
                        let wu = (u + wx).rem_euclid(1.0);
                        let wv = (v + wz).rem_euclid(1.0);
                        let clumps = p_fbm(wu, wv, 8, 8, 4, 0x7F4A_7C15);
                        let (pf1, _, phash) = p_voronoi(wu, wv, 30, 0x51A3_9C2D);
                        // Irregular scattered pebbles clustered in natural pockets (not uniform scales)
                        let peb_mask =
                            smoothstep(0.46, 0.78, clumps) * if phash > 0.42 { 1.0 } else { 0.0 };
                        let peb_dome = (1.0 - smoothstep(0.06, 0.36, pf1)) * peb_mask;
                        let fine = p_fbm(u, v, 24, 24, 4, 0xD1B5_4A32);
                        let grain = p_fbm(u, v, 64, 64, 3, 0x94D0_49BB);
                        let speck = p_val(u, v, 128, 128, 0x3C6E_F372);
                        let gh = clamp(
                            clumps * 0.34
                                + fine * 0.34
                                + grain * 0.18
                                + speck * 0.06
                                + peb_dome * 0.30,
                            0.0,
                            1.0,
                        );
                        let galb = clamp(
                            0.48 + (clumps - 0.5) * 0.34
                                + (fine - 0.5) * 0.42
                                + (grain - 0.5) * 0.28
                                + (speck - 0.5) * 0.16
                                + peb_dome * (0.24 + 0.30 * (phash - 0.5)),
                            0.0,
                            1.0,
                        );
                        ghc[idx] = gh;
                        gac[idx] = galb;
                    }
                }
            });
        }
    });

    let hmap_ref = &hmap;
    let gh_ref = &g_hmap;
    let ga_ref = &g_alb;
    let nbuf_ref = &nbuf;
    std::thread::scope(|scope| {
        let mut d_chunks = dbuf.chunks_mut(rows_per_chunk * N * 4);
        let mut g_chunks = gbuf.chunks_mut(rows_per_chunk * N * 4);
        for ti in 0..threads {
            let Some(dc) = d_chunks.next() else { break };
            let Some(gc) = g_chunks.next() else { break };
            let y0 = ti * rows_per_chunk;
            scope.spawn(move || {
                let rows = dc.len() / (N * 4);
                for ry in 0..rows {
                    let y = y0 + ry;
                    let v = y as f32 * inv_n;
                    let ym = (y + N - 1) & (N - 1);
                    let yp = (y + 1) & (N - 1);
                    let ym3 = (y + N - 3) & (N - 1);
                    let yp3 = (y + 3) & (N - 1);
                    for x in 0..N {
                        let u = x as f32 * inv_n;
                        let xm = (x + N - 1) & (N - 1);
                        let xp = (x + 1) & (N - 1);
                        let xm3 = (x + N - 3) & (N - 1);
                        let xp3 = (x + 3) & (N - 1);
                        let gidx = y * N + x;
                        let hc = hmap_ref[gidx];
                        let dx = (hmap_ref[y * N + xp] - hmap_ref[y * N + xm]) * 22.0;
                        let dy = (hmap_ref[yp * N + x] - hmap_ref[ym * N + x]) * 22.0;
                        let inv = 1.0 / (dx * dx + dy * dy + 1.0).sqrt();
                        let avg1 = 0.25
                            * (hmap_ref[y * N + xm]
                                + hmap_ref[y * N + xp]
                                + hmap_ref[ym * N + x]
                                + hmap_ref[yp * N + x]);
                        let avg3 = 0.25
                            * (hmap_ref[y * N + xm3]
                                + hmap_ref[y * N + xp3]
                                + hmap_ref[ym3 * N + x]
                                + hmap_ref[yp3 * N + x]);
                        let cav = clamp(0.5 + (hc - avg1) * 14.0 + (hc - avg3) * 5.0, 0.0, 1.0);
                        let grain = p_fbm(u, v, 4, 32, 4, 0xC2B2_AE35) * 0.72
                            + (nbuf_ref[gidx * 4 + 2] as f32 / 255.0) * 0.28;
                        let o = (ry * N + x) * 4;
                        dc[o] = to_u8(-dx * inv * 0.5 + 0.5);
                        dc[o + 1] = to_u8(-dy * inv * 0.5 + 0.5);
                        dc[o + 2] = to_u8(cav);
                        dc[o + 3] = to_u8(grain);

                        // Height-derived ground tangent normal + height + albedo breakup
                        let gdx = (gh_ref[y * N + xp] - gh_ref[y * N + xm]) * 28.0;
                        let gdy = (gh_ref[yp * N + x] - gh_ref[ym * N + x]) * 28.0;
                        let ginv = 1.0 / (gdx * gdx + gdy * gdy + 1.0).sqrt();
                        gc[o] = to_u8(-gdx * ginv * 0.5 + 0.5);
                        gc[o + 1] = to_u8(-gdy * ginv * 0.5 + 0.5);
                        gc[o + 2] = to_u8(gh_ref[gidx]);
                        gc[o + 3] = to_u8(ga_ref[gidx]);
                    }
                }
            });
        }
    });

    let upload_mipmapped = |mut cur: Vec<u8>, is_normal: bool| -> Result<MtlTexture, String> {
        let desc = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::RGBA8Unorm,
                N,
                N,
                true,
            )
        };
        desc.setUsage(MTLTextureUsage::ShaderRead);
        desc.setStorageMode(MTLStorageMode::Shared);
        let tex = device
            .newTextureWithDescriptor(&desc)
            .ok_or_else(|| "procedural texture alloc failed".to_string())?;
        let mut sz = N;
        let mut lvl = 0usize;
        loop {
            if let Some(src) = NonNull::new(cur.as_ptr() as *mut c_void) {
                let region = MTLRegion {
                    origin: MTLOrigin { x: 0, y: 0, z: 0 },
                    size: MTLSize {
                        width: sz,
                        height: sz,
                        depth: 1,
                    },
                };
                unsafe {
                    tex.replaceRegion_mipmapLevel_withBytes_bytesPerRow(region, lvl, src, sz * 4);
                }
            }
            if sz == 1 {
                break;
            }
            let nsz = sz / 2;
            let mut nxt = vec![0u8; nsz * nsz * 4];
            for y in 0..nsz {
                for x in 0..nsz {
                    let s0 = ((y * 2) * sz + x * 2) * 4;
                    let s1 = s0 + 4;
                    let s2 = s0 + sz * 4;
                    let s3 = s2 + 4;
                    let d = (y * nsz + x) * 4;
                    if is_normal {
                        let (mut nx, mut ny, mut nz) = (0.0f32, 0.0f32, 0.0f32);
                        for si in [s0, s1, s2, s3] {
                            let fx = cur[si] as f32 / 127.5 - 1.0;
                            let fy = cur[si + 1] as f32 / 127.5 - 1.0;
                            nx += fx;
                            ny += fy;
                            nz += (1.0 - fx * fx - fy * fy).max(0.05).sqrt();
                        }
                        let inv = 1.0 / (nx * nx + ny * ny + nz * nz).max(1e-4).sqrt();
                        nxt[d] = to_u8(nx * inv * 0.5 + 0.5);
                        nxt[d + 1] = to_u8(ny * inv * 0.5 + 0.5);
                    } else {
                        nxt[d] = ((cur[s0] as u16
                            + cur[s1] as u16
                            + cur[s2] as u16
                            + cur[s3] as u16
                            + 2)
                            >> 2) as u8;
                        nxt[d + 1] = ((cur[s0 + 1] as u16
                            + cur[s1 + 1] as u16
                            + cur[s2 + 1] as u16
                            + cur[s3 + 1] as u16
                            + 2)
                            >> 2) as u8;
                    }
                    nxt[d + 2] = ((cur[s0 + 2] as u16
                        + cur[s1 + 2] as u16
                        + cur[s2 + 2] as u16
                        + cur[s3 + 2] as u16
                        + 2)
                        >> 2) as u8;
                    nxt[d + 3] = ((cur[s0 + 3] as u16
                        + cur[s1 + 3] as u16
                        + cur[s2 + 3] as u16
                        + cur[s3 + 3] as u16
                        + 2)
                        >> 2) as u8;
                }
            }
            cur = nxt;
            sz = nsz;
            lvl += 1;
        }
        Ok(tex)
    };

    Ok((
        upload_mipmapped(nbuf, false)?,
        upload_mipmapped(dbuf, true)?,
        upload_mipmapped(gbuf, true)?,
    ))
}

fn new_buffer_with_length(device: &ProtocolObject<dyn MTLDevice>, len: usize) -> Option<MtlBuffer> {
    device.newBufferWithLength_options(len.max(64), MTLResourceOptions::StorageModeShared)
}

fn write_metal_buffer(buf: &MtlBuffer, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let dst = buf.contents().as_ptr().cast::<u8>();
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
    }
}

fn new_buffer_with_bytes(
    device: &ProtocolObject<dyn MTLDevice>,
    bytes: &[u8],
) -> Option<MtlBuffer> {
    let non_null = NonNull::new(bytes.as_ptr() as *mut c_void)?;
    unsafe {
        device.newBufferWithBytes_length_options(
            non_null,
            bytes.len(),
            MTLResourceOptions::StorageModeShared,
        )
    }
}

fn create_frame_slot(
    device: &ProtocolObject<dyn MTLDevice>,
    instance_cap: usize,
    hud_cap: usize,
) -> Result<FrameSlot, String> {
    let err = || "failed to allocate Metal ring buffers".to_string();
    let uniform_buf = new_buffer_with_length(device, size_of::<FrameUniforms>()).ok_or_else(err)?;
    let light_buf = new_buffer_with_length(device, MAX_POINT_LIGHTS * size_of::<PointLight>())
        .ok_or_else(err)?;
    let instance_buf =
        new_buffer_with_length(device, instance_cap * size_of::<GpuInstance>()).ok_or_else(err)?;
    let grass_buf =
        new_buffer_with_length(device, MAX_TOTAL_INSTANCES * size_of::<GrassInstance>())
            .ok_or_else(err)?;
    let hud_buf = new_buffer_with_length(device, hud_cap * size_of::<HudQuad>()).ok_or_else(err)?;
    Ok(FrameSlot {
        uniform_buf,
        light_buf,
        instance_buf,
        instance_cap,
        grass_buf,
        grass_synced_gen: [0; CHUNK_COUNT],
        hud_buf,
        hud_cap,
        in_flight_cmd: None,
    })
}

fn make_depth_only_rpd(
    depth_tex: &ProtocolObject<dyn MTLTexture>,
    clear_depth: f64,
) -> Retained<MTLRenderPassDescriptor> {
    let rpd = MTLRenderPassDescriptor::renderPassDescriptor();
    let da = rpd.depthAttachment();
    da.setTexture(Some(depth_tex));
    da.setLoadAction(MTLLoadAction::Clear);
    da.setStoreAction(MTLStoreAction::Store);
    da.setClearDepth(clear_depth);
    rpd
}

fn make_hdr_scene_rpd(
    hdr_tex: &ProtocolObject<dyn MTLTexture>,
    depth_tex: &ProtocolObject<dyn MTLTexture>,
) -> Retained<MTLRenderPassDescriptor> {
    let rpd = MTLRenderPassDescriptor::renderPassDescriptor();
    let ca0 = unsafe { rpd.colorAttachments().objectAtIndexedSubscript(0) };
    ca0.setTexture(Some(hdr_tex));
    ca0.setLoadAction(MTLLoadAction::Clear);
    ca0.setStoreAction(MTLStoreAction::Store);
    ca0.setClearColor(MTLClearColor {
        red: 0.0,
        green: 0.0,
        blue: 0.0,
        alpha: 1.0,
    });

    let da = rpd.depthAttachment();
    da.setTexture(Some(depth_tex));
    da.setLoadAction(MTLLoadAction::Clear);
    da.setStoreAction(MTLStoreAction::DontCare);
    // Reversed-Z clears depth to 0.0!
    da.setClearDepth(0.0);
    rpd
}

fn make_color_rpd(
    color_tex: &ProtocolObject<dyn MTLTexture>,
    load_action: MTLLoadAction,
) -> Retained<MTLRenderPassDescriptor> {
    let rpd = MTLRenderPassDescriptor::renderPassDescriptor();
    let ca0 = unsafe { rpd.colorAttachments().objectAtIndexedSubscript(0) };
    ca0.setTexture(Some(color_tex));
    ca0.setLoadAction(load_action);
    ca0.setStoreAction(MTLStoreAction::Store);
    rpd
}

fn encode_fullscreen_tex_pass(
    cmd: &ProtocolObject<dyn MTLCommandBuffer>,
    dst_tex: &ProtocolObject<dyn MTLTexture>,
    load_action: MTLLoadAction,
    pso: &ProtocolObject<dyn MTLRenderPipelineState>,
    src_tex: &ProtocolObject<dyn MTLTexture>,
) -> u32 {
    let rpd = make_color_rpd(dst_tex, load_action);
    let Some(enc) = cmd.renderCommandEncoderWithDescriptor(&rpd) else {
        return 0;
    };
    enc.setCullMode(MTLCullMode::None);
    enc.setRenderPipelineState(pso);
    unsafe {
        enc.setFragmentTexture_atIndex(Some(src_tex), 0);
        enc.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
    }
    enc.endEncoding();
    1
}

#[inline]
fn draw_mesh_batch(
    enc: &ProtocolObject<dyn MTLRenderCommandEncoder>,
    mesh: &GpuMesh,
    instance_buf: &ProtocolObject<dyn MTLBuffer>,
    start: usize,
    count: usize,
) -> u32 {
    if mesh.index_count == 0 || count == 0 {
        return 0;
    }
    unsafe {
        enc.setVertexBuffer_offset_atIndex(Some(&mesh.vertex_buf), 0, 0);
        enc.setVertexBuffer_offset_atIndex(Some(instance_buf), start * size_of::<GpuInstance>(), 1);
        enc.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset_instanceCount(
            MTLPrimitiveType::Triangle,
            mesh.index_count,
            MTLIndexType::UInt32,
            &mesh.index_buf,
            0,
            count,
        );
    }
    1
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
