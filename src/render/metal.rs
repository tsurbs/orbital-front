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

use crate::math::Vec3;
use crate::procgen::grass::{GRASS_MESH_COUNT, build_grass_meshes};
use crate::render::RenderStats;
use crate::render::font::{ATLAS_HEIGHT, ATLAS_WIDTH, build_font_atlas};
use crate::render::frame_pack::{
    FramePacker, FrameUniforms, GpuInstance, MAX_POINT_LIGHTS, SHADOW_MAP_SIZE,
    build_frame_uniforms, pack_point_lights,
};
use crate::render::grass::{
    CHUNK_COUNT, GrassField, GrassInstance, MAX_PER_CHUNK, MAX_TOTAL_INSTANCES,
};
use crate::render::hud::HudQuad;
use crate::render::png::write_bgra_png;
use crate::render::shaders::SHADER_SOURCE;
use crate::render::textures::{TEX_DIM, bake_procedural_textures, downsample_rgba8_mip};
use crate::types::{MeshData, MeshId, PointLight, SceneSnapshot};
use crate::world::World;

const RING_SLOTS: usize = 3;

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
    packer: FramePacker,
    visible_lights: Vec<PointLight>,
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
                packer: FramePacker::new(),
                visible_lights: Vec::with_capacity(MAX_POINT_LIGHTS),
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
                self.packer.set_mesh_bounds(*mesh_id, data);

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
        let (mut uniforms, basis, _) =
            build_frame_uniforms(snapshot, self.width, self.height, false);
        let shadow_fade = basis.shadow_fade;
        pack_point_lights(
            &snapshot.lights,
            &basis,
            &mut uniforms,
            &mut self.visible_lights,
        );

        // 2. Frustum-cull & partition instances into shadow, opaque (occluder-first), sorted transparent, & additive.
        let mut total_instances =
            self.packer
                .prepare_instance_batches(snapshot, &basis, shadow_fade > 0.01);

        // 2b. Frustum- and distance-cull active outdoor grass chunks (zero heap allocations).
        total_instances += self
            .packer
            .collect_grass(&self.grass_field, snapshot, &basis);

        // 3. Generate GPU-instanced 2D HUD quads.
        self.packer.pack_hud(snapshot, self.width, self.height);

        // 4. Upload per-frame uniforms, point lights, instances, and HUD quads to ring slot.
        let lights_ptr = self.visible_lights.as_ptr();
        let lights_len = self.visible_lights.len();
        // Safety: `self.visible_lights` is disjoint from `self.slots` and immutable during upload.
        let visible_lights = unsafe { core::slice::from_raw_parts(lights_ptr, lights_len) };
        self.upload_slot_buffers(slot_idx, &uniforms, visible_lights);

        // 5. Encode Metal command buffer passes.
        let mut draw_calls = 0u32;
        let Some(cmd) = self.queue.commandBuffer() else {
            return (0, total_instances);
        };

        let slot = &self.slots[slot_idx];

        // Pass 1: Directional Shadow Map (when below upper atmosphere)
        if shadow_fade > 0.01 && !self.packer.shadow_batches.is_empty() {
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

                for batch in &self.packer.shadow_batches {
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
                if !self.packer.opaque_batches.is_empty() || !self.packer.grass_draws.is_empty() {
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

                    for batch in &self.packer.opaque_batches {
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

                    if !self.packer.grass_draws.is_empty() {
                        for mesh_idx in 0..GRASS_MESH_COUNT {
                            let Some(mesh) = &self.grass_meshes[mesh_idx] else {
                                continue;
                            };
                            let mut bound = false;
                            for draw in &self.packer.grass_draws {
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
                if !self.packer.transparent_batches.is_empty() {
                    enc.setRenderPipelineState(&self.pipelines.transparent);
                    enc.setDepthStencilState(Some(&self.dss_rev_z_read));
                    unsafe {
                        enc.setVertexBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 2);
                        enc.setFragmentBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 0);
                        enc.setFragmentTexture_atIndex(Some(&self.noise_tex), 0);
                    }

                    for batch in &self.packer.transparent_batches {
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
                if !self.packer.additive_batches.is_empty() {
                    enc.setRenderPipelineState(&self.pipelines.additive);
                    enc.setDepthStencilState(Some(&self.dss_rev_z_read));
                    unsafe {
                        enc.setVertexBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 2);
                        enc.setFragmentBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 0);
                    }

                    for batch in &self.packer.additive_batches {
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
                if !self.packer.hud_quads.is_empty() {
                    enc.setRenderPipelineState(&self.pipelines.hud);
                    unsafe {
                        enc.setVertexBuffer_offset_atIndex(Some(&slot.hud_buf), 0, 0);
                        enc.setVertexBuffer_offset_atIndex(Some(&slot.uniform_buf), 0, 1);
                        enc.setFragmentTexture_atIndex(Some(&self.font_tex), 0);
                        enc.drawPrimitives_vertexStart_vertexCount_instanceCount(
                            MTLPrimitiveType::Triangle,
                            0,
                            6,
                            self.packer.hud_quads.len(),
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
        if self.packer.staged_instances.len() > slot.instance_cap {
            let new_cap = self
                .packer
                .staged_instances
                .len()
                .next_power_of_two()
                .max(4096);
            if let Some(new_buf) =
                new_buffer_with_length(device, new_cap * size_of::<GpuInstance>())
            {
                slot.instance_buf = new_buf;
                slot.instance_cap = new_cap;
            }
        }
        let inst_count = self.packer.staged_instances.len().min(slot.instance_cap);
        write_metal_buffer(
            &slot.instance_buf,
            bytemuck::cast_slice(&self.packer.staged_instances[..inst_count]),
        );

        // Grow shared HUD buffer if needed
        if self.packer.hud_quads.len() > slot.hud_cap {
            let new_cap = self.packer.hud_quads.len().next_power_of_two().max(2048);
            if let Some(new_buf) = new_buffer_with_length(device, new_cap * size_of::<HudQuad>()) {
                slot.hud_buf = new_buf;
                slot.hud_cap = new_cap;
            }
        }
        let hud_count = self.packer.hud_quads.len().min(slot.hud_cap);
        write_metal_buffer(
            &slot.hud_buf,
            bytemuck::cast_slice(&self.packer.hud_quads[..hud_count]),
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

/// Uploads the three shared seamless tileable `512x512` mipmapped `RGBA8Unorm` procedural
/// PBR textures baked by `crate::render::textures::bake_procedural_textures`.
#[inline(never)]
fn create_procedural_textures(
    device: &ProtocolObject<dyn MTLDevice>,
) -> Result<(MtlTexture, MtlTexture, MtlTexture), String> {
    let baked = bake_procedural_textures();

    let upload_mipmapped = |mut cur: Vec<u8>, is_normal: bool| -> Result<MtlTexture, String> {
        let desc = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::RGBA8Unorm,
                TEX_DIM,
                TEX_DIM,
                true,
            )
        };
        desc.setUsage(MTLTextureUsage::ShaderRead);
        desc.setStorageMode(MTLStorageMode::Shared);
        let tex = device
            .newTextureWithDescriptor(&desc)
            .ok_or_else(|| "procedural texture alloc failed".to_string())?;
        let mut sz = TEX_DIM;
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
            cur = downsample_rgba8_mip(&cur, sz, is_normal);
            sz /= 2;
            lvl += 1;
        }
        Ok(tex)
    };

    Ok((
        upload_mipmapped(baked.noise, false)?,
        upload_mipmapped(baked.detail, true)?,
        upload_mipmapped(baked.ground, true)?,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Mat4;
    use crate::types::{AltitudeRegime, GamePhase, RenderInstance, Vertex};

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
