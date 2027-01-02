//! Raw OpenGL ES 3.0 (`libGLESv3.so`) HDR PBR renderer for native Android (`aarch64-linux-android`).
//!
//! Zero external OpenGL crates: links directly against Android NDK `GLESv3` via raw C-ABI FFI.
//! Compiles the exact same canonical GLSL ES 3.00 shaders as WebGL2 (`crate::render::glsl_es3`):
//! - `512x512` mipmapped procedural PBR textures (`noise_tex`, `detail_tex`, `ground_tex`) + `128x48` `R8` `font_tex`
//! - All `48` procedural meshes (`0..44` `MeshId` + `44..48` grass) with live `Terrain`/`PlanetSphere` hot-swap
//! - `FrameUniforms` (`416 B`, OpenGL `[-1, +1]` Z) and `PointLights` (`32 * 32 B`) `std140` UBOs
//! - 5-pass HDR pipeline: Shadow (`2048` HIGH / `1024` PERF `DEPTH_COMPONENT24` + 12-tap Vogel / 4-tap PCF),
//!   HDR Offscreen FBO (`RGBA16F` when `GL_EXT_color_buffer_float` available, graceful `RGBA8` fallback) with
//!   Opaque PBR -> Grass -> Sky Dome @ z=1.0 -> Transparent -> Additive HDR Glow,
//!   3-level Kawase Bloom (bypassed in `PERF` mode), ACES Filmic Composite, and single-draw instanced GPU HUD.
//! - Full EGL context-loss recovery via `on_surface_created()` / `on_surface_changed(w, h)`.

#[cfg(target_os = "android")]
use core::ffi::{CStr, c_char, c_void};
use core::mem::size_of;
#[cfg(target_os = "android")]
use core::ptr;

use crate::render::frame_pack::{FrameUniforms, GpuInstance};
use crate::render::grass::GrassInstance;
use crate::render::hud::HudQuad;
use crate::types::{PointLight, Vertex};

#[cfg(target_os = "android")]
use crate::render::font::{ATLAS_HEIGHT, ATLAS_WIDTH, build_font_atlas};
#[cfg(target_os = "android")]
use crate::render::frame_pack::{DrawBatch, is_mesh_backface_cullable};
#[cfg(target_os = "android")]
use crate::render::glsl_es3::{ShaderStage, stage_parts};
#[cfg(target_os = "android")]
use crate::render::textures::{TEX_DIM, bake_procedural_textures};
#[cfg(target_os = "android")]
use crate::types::MeshData;

pub const SHADOW_SIZE_HIGH: i32 = 2048;
pub const SHADOW_SIZE_PERF: i32 = 1024;
pub const VERTEX_STRIDE: usize = 48; // 12 f32: pos3, norm3, uv2, col4
pub const INSTANCE_STRIDE: usize = 96; // 24 f32: mat4 model (16) + color (4) + material (4)
pub const HUD_QUAD_STRIDE: usize = 64; // 16 f32: rect (4) + uv_rect (4) + color (4) + params (4)
pub const UNIFORMS_BYTES: usize = 416; // 104 f32 (std140 FrameUniforms)
pub const LIGHTS_BYTES: usize = 1024; // 32 * 32 bytes (std140 PointLights)

pub const PASS_SHADOW: usize = 0;
pub const PASS_OPAQUE: usize = 1;
pub const PASS_ADDITIVE: usize = 2;
pub const PASS_GRASS: usize = 3;
pub const PASS_TRANSPARENT: usize = 4;

const _: () = {
    assert!(size_of::<Vertex>() == VERTEX_STRIDE);
    assert!(size_of::<GpuInstance>() == INSTANCE_STRIDE);
    assert!(size_of::<GrassInstance>() == INSTANCE_STRIDE);
    assert!(size_of::<HudQuad>() == HUD_QUAD_STRIDE);
    assert!(size_of::<FrameUniforms>() == UNIFORMS_BYTES);
    assert!(size_of::<PointLight>() * 32 == LIGHTS_BYTES);
};

// ============================================================================
// Raw Android OpenGL ES 3.0 FFI Bindings (`libGLESv3.so`, Zero External Crates)
// ============================================================================

#[cfg(target_os = "android")]
#[allow(dead_code)]
mod gl {
    use core::ffi::{c_char, c_void};

    pub type GLenum = u32;
    pub type GLboolean = u8;
    pub type GLbitfield = u32;
    pub type GLint = i32;
    pub type GLsizei = i32;
    pub type GLuint = u32;
    pub type GLfloat = f32;
    pub type GLubyte = u8;
    pub type GLsizeiptr = isize;
    pub type GLintptr = isize;

    pub const GL_FALSE: GLboolean = 0;
    pub const GL_TRUE: GLboolean = 1;
    pub const GL_NONE: GLenum = 0;
    pub const GL_ZERO: GLenum = 0;
    pub const GL_ONE: GLenum = 1;
    pub const GL_TRIANGLES: GLenum = 0x0004;
    pub const GL_LEQUAL: GLenum = 0x0203;
    pub const GL_SRC_ALPHA: GLenum = 0x0302;
    pub const GL_ONE_MINUS_SRC_ALPHA: GLenum = 0x0303;
    pub const GL_BACK: GLenum = 0x0405;
    pub const GL_CCW: GLenum = 0x0901;
    pub const GL_CULL_FACE: GLenum = 0x0B44;
    pub const GL_DEPTH_TEST: GLenum = 0x0B71;
    pub const GL_BLEND: GLenum = 0x0BE2;
    pub const GL_UNPACK_ALIGNMENT: GLenum = 0x0CF5;
    pub const GL_TEXTURE_2D: GLenum = 0x0DE1;
    pub const GL_UNSIGNED_BYTE: GLenum = 0x1401;
    pub const GL_UNSIGNED_INT: GLenum = 0x1405;
    pub const GL_FLOAT: GLenum = 0x1406;
    pub const GL_HALF_FLOAT: GLenum = 0x140B;
    pub const GL_DEPTH_COMPONENT: GLenum = 0x1902;
    pub const GL_RED: GLenum = 0x1903;
    pub const GL_RGBA: GLenum = 0x1908;
    pub const GL_EXTENSIONS: GLenum = 0x1F03;
    pub const GL_NEAREST: GLint = 0x2600;
    pub const GL_LINEAR: GLint = 0x2601;
    pub const GL_LINEAR_MIPMAP_LINEAR: GLint = 0x2703;
    pub const GL_TEXTURE_MAG_FILTER: GLenum = 0x2800;
    pub const GL_TEXTURE_MIN_FILTER: GLenum = 0x2801;
    pub const GL_TEXTURE_WRAP_S: GLenum = 0x2802;
    pub const GL_TEXTURE_WRAP_T: GLenum = 0x2803;
    pub const GL_REPEAT: GLint = 0x2901;
    pub const GL_FUNC_ADD: GLenum = 0x8006;
    pub const GL_POLYGON_OFFSET_FILL: GLenum = 0x8037;
    pub const GL_RGBA8: GLint = 0x8058;
    pub const GL_CLAMP_TO_EDGE: GLint = 0x812F;
    pub const GL_DEPTH_COMPONENT24: GLint = 0x81A6;
    pub const GL_NUM_EXTENSIONS: GLenum = 0x821D;
    pub const GL_R8: GLint = 0x8229;
    pub const GL_TEXTURE0: GLenum = 0x84C0;
    pub const GL_TEXTURE_MAX_ANISOTROPY_EXT: GLenum = 0x84FE;
    pub const GL_MAX_TEXTURE_MAX_ANISOTROPY_EXT: GLenum = 0x84FF;
    pub const GL_RGBA16F: GLint = 0x881A;
    pub const GL_TEXTURE_COMPARE_MODE: GLenum = 0x884C;
    pub const GL_TEXTURE_COMPARE_FUNC: GLenum = 0x884D;
    pub const GL_COMPARE_REF_TO_TEXTURE: GLint = 0x884E;
    pub const GL_ARRAY_BUFFER: GLenum = 0x8892;
    pub const GL_ELEMENT_ARRAY_BUFFER: GLenum = 0x8893;
    pub const GL_STREAM_DRAW: GLenum = 0x88E0;
    pub const GL_STATIC_DRAW: GLenum = 0x88E4;
    pub const GL_DYNAMIC_DRAW: GLenum = 0x88E8;
    pub const GL_UNIFORM_BUFFER: GLenum = 0x8A11;
    pub const GL_FRAGMENT_SHADER: GLenum = 0x8B30;
    pub const GL_VERTEX_SHADER: GLenum = 0x8B31;
    pub const GL_COMPILE_STATUS: GLenum = 0x8B81;
    pub const GL_LINK_STATUS: GLenum = 0x8B82;
    pub const GL_INFO_LOG_LENGTH: GLenum = 0x8B84;
    pub const GL_FRAMEBUFFER_COMPLETE: GLenum = 0x8CD5;
    pub const GL_COLOR_ATTACHMENT0: GLenum = 0x8CE0;
    pub const GL_DEPTH_ATTACHMENT: GLenum = 0x8D00;
    pub const GL_FRAMEBUFFER: GLenum = 0x8D40;
    pub const GL_RENDERBUFFER: GLenum = 0x8D41;
    pub const GL_DEPTH_BUFFER_BIT: GLbitfield = 0x0000_0100;
    pub const GL_COLOR_BUFFER_BIT: GLbitfield = 0x0000_4000;
    pub const GL_INVALID_INDEX: GLuint = 0xFFFF_FFFF;

    #[link(name = "GLESv3")]
    unsafe extern "C" {
        pub fn glActiveTexture(texture: GLenum);
        pub fn glAttachShader(program: GLuint, shader: GLuint);
        pub fn glBindBuffer(target: GLenum, buffer: GLuint);
        pub fn glBindBufferBase(target: GLenum, index: GLuint, buffer: GLuint);
        pub fn glBindFramebuffer(target: GLenum, framebuffer: GLuint);
        pub fn glBindRenderbuffer(target: GLenum, renderbuffer: GLuint);
        pub fn glBindTexture(target: GLenum, texture: GLuint);
        pub fn glBindVertexArray(array: GLuint);
        pub fn glBlendEquation(mode: GLenum);
        pub fn glBlendFuncSeparate(
            sfactor_rgb: GLenum,
            dfactor_rgb: GLenum,
            sfactor_alpha: GLenum,
            dfactor_alpha: GLenum,
        );
        pub fn glBufferData(target: GLenum, size: GLsizeiptr, data: *const c_void, usage: GLenum);
        pub fn glBufferSubData(
            target: GLenum,
            offset: GLintptr,
            size: GLsizeiptr,
            data: *const c_void,
        );
        pub fn glCheckFramebufferStatus(target: GLenum) -> GLenum;
        pub fn glClear(mask: GLbitfield);
        pub fn glClearColor(red: GLfloat, green: GLfloat, blue: GLfloat, alpha: GLfloat);
        pub fn glClearDepthf(d: GLfloat);
        pub fn glColorMask(red: GLboolean, green: GLboolean, blue: GLboolean, alpha: GLboolean);
        pub fn glCompileShader(shader: GLuint);
        pub fn glCreateProgram() -> GLuint;
        pub fn glCreateShader(type_: GLenum) -> GLuint;
        pub fn glCullFace(mode: GLenum);
        pub fn glDeleteBuffers(n: GLsizei, buffers: *const GLuint);
        pub fn glDeleteFramebuffers(n: GLsizei, framebuffers: *const GLuint);
        pub fn glDeleteProgram(program: GLuint);
        pub fn glDeleteRenderbuffers(n: GLsizei, renderbuffers: *const GLuint);
        pub fn glDeleteShader(shader: GLuint);
        pub fn glDeleteTextures(n: GLsizei, textures: *const GLuint);
        pub fn glDeleteVertexArrays(n: GLsizei, arrays: *const GLuint);
        pub fn glDepthFunc(func: GLenum);
        pub fn glDepthMask(flag: GLboolean);
        pub fn glDisable(cap: GLenum);
        pub fn glDrawArrays(mode: GLenum, first: GLint, count: GLsizei);
        pub fn glDrawArraysInstanced(
            mode: GLenum,
            first: GLint,
            count: GLsizei,
            instancecount: GLsizei,
        );
        pub fn glDrawBuffers(n: GLsizei, bufs: *const GLenum);
        pub fn glDrawElementsInstanced(
            mode: GLenum,
            count: GLsizei,
            type_: GLenum,
            indices: *const c_void,
            instancecount: GLsizei,
        );
        pub fn glEnable(cap: GLenum);
        pub fn glEnableVertexAttribArray(index: GLuint);
        pub fn glFramebufferRenderbuffer(
            target: GLenum,
            attachment: GLenum,
            renderbuffertarget: GLenum,
            renderbuffer: GLuint,
        );
        pub fn glFramebufferTexture2D(
            target: GLenum,
            attachment: GLenum,
            textarget: GLenum,
            texture: GLuint,
            level: GLint,
        );
        pub fn glFrontFace(mode: GLenum);
        pub fn glGenBuffers(n: GLsizei, buffers: *mut GLuint);
        pub fn glGenFramebuffers(n: GLsizei, framebuffers: *mut GLuint);
        pub fn glGenRenderbuffers(n: GLsizei, renderbuffers: *mut GLuint);
        pub fn glGenTextures(n: GLsizei, textures: *mut GLuint);
        pub fn glGenVertexArrays(n: GLsizei, arrays: *mut GLuint);
        pub fn glGenerateMipmap(target: GLenum);
        pub fn glGetFloatv(pname: GLenum, data: *mut GLfloat);
        pub fn glGetIntegerv(pname: GLenum, data: *mut GLint);
        pub fn glGetProgramInfoLog(
            program: GLuint,
            buf_size: GLsizei,
            length: *mut GLsizei,
            info_log: *mut c_char,
        );
        pub fn glGetProgramiv(program: GLuint, pname: GLenum, params: *mut GLint);
        pub fn glGetShaderInfoLog(
            shader: GLuint,
            buf_size: GLsizei,
            length: *mut GLsizei,
            info_log: *mut c_char,
        );
        pub fn glGetShaderiv(shader: GLuint, pname: GLenum, params: *mut GLint);
        pub fn glGetStringi(name: GLenum, index: GLuint) -> *const GLubyte;
        pub fn glGetUniformBlockIndex(program: GLuint, uniform_block_name: *const c_char)
        -> GLuint;
        pub fn glGetUniformLocation(program: GLuint, name: *const c_char) -> GLint;
        pub fn glInvalidateFramebuffer(
            target: GLenum,
            num_attachments: GLsizei,
            attachments: *const GLenum,
        );
        pub fn glLinkProgram(program: GLuint);
        pub fn glPixelStorei(pname: GLenum, param: GLint);
        pub fn glPolygonOffset(factor: GLfloat, units: GLfloat);
        pub fn glReadBuffer(src: GLenum);
        pub fn glRenderbufferStorage(
            target: GLenum,
            internalformat: GLenum,
            width: GLsizei,
            height: GLsizei,
        );
        pub fn glShaderSource(
            shader: GLuint,
            count: GLsizei,
            string: *const *const c_char,
            length: *const GLint,
        );
        pub fn glTexImage2D(
            target: GLenum,
            level: GLint,
            internalformat: GLint,
            width: GLsizei,
            height: GLsizei,
            border: GLint,
            format: GLenum,
            type_: GLenum,
            pixels: *const c_void,
        );
        pub fn glTexParameterf(target: GLenum, pname: GLenum, param: GLfloat);
        pub fn glTexParameteri(target: GLenum, pname: GLenum, param: GLint);
        pub fn glUniform1f(location: GLint, v0: GLfloat);
        pub fn glUniform1i(location: GLint, v0: GLint);
        pub fn glUniformBlockBinding(
            program: GLuint,
            uniform_block_index: GLuint,
            uniform_block_binding: GLuint,
        );
        pub fn glUseProgram(program: GLuint);
        pub fn glVertexAttribDivisor(index: GLuint, divisor: GLuint);
        pub fn glVertexAttribPointer(
            index: GLuint,
            size: GLint,
            type_: GLenum,
            normalized: GLboolean,
            stride: GLsizei,
            pointer: *const c_void,
        );
        pub fn glViewport(x: GLint, y: GLint, width: GLsizei, height: GLsizei);
    }
}

// ============================================================================
// Android OpenGL ES 3.0 Renderer Implementation
// ============================================================================

#[cfg(target_os = "android")]
#[derive(Clone, Copy, Default)]
struct GlMesh {
    vao: gl::GLuint,
    vbo: gl::GLuint,
    ibo: gl::GLuint,
    index_count: i32,
}

#[cfg(target_os = "android")]
#[derive(Default)]
struct GlPrograms {
    shadow: gl::GLuint,
    sky: gl::GLuint,
    opaque: gl::GLuint,
    grass: gl::GLuint,
    transparent: gl::GLuint,
    additive: gl::GLuint,
    bloom_extract: gl::GLuint,
    bloom_down: gl::GLuint,
    bloom_up: gl::GLuint,
    composite: gl::GLuint,
    hud: gl::GLuint,
    perf_locs: [(gl::GLuint, gl::GLint); 5],
}

/// Borrowed per-frame slices passed into [`Gles3Renderer::render_frame`] (zero allocations).
#[cfg(target_os = "android")]
pub struct Gles3FrameData<'a> {
    pub uniforms: &'a FrameUniforms,
    pub lights: &'a [PointLight],
    pub staged_instances: &'a [GpuInstance],
    pub shadow_range: (usize, usize),
    pub shadow_batches: &'a [DrawBatch],
    pub opaque_range: (usize, usize),
    pub opaque_batches: &'a [DrawBatch],
    pub transparent_range: (usize, usize),
    pub transparent_batches: &'a [DrawBatch],
    pub additive_range: (usize, usize),
    pub additive_batches: &'a [DrawBatch],
    pub grass_instances: &'a [GrassInstance],
    pub grass_batches: &'a [DrawBatch],
    pub hud_quads: &'a [HudQuad],
}

/// Per-frame draw telemetry returned by [`Gles3Renderer::render_frame`].
#[cfg(target_os = "android")]
#[derive(Debug, Clone, Copy, Default)]
pub struct Gles3Stats {
    pub draw_calls: u32,
    pub instances: u32,
}

/// Native Android OpenGL ES 3.0 HDR PBR renderer with full EGL context-loss recovery.
#[cfg(target_os = "android")]
pub struct Gles3Renderer {
    width: i32,
    height: i32,
    perf_mode: bool,
    shadow_size: i32,
    surface_ready: bool,

    // Hardware capability flags probed on surface creation
    ext_float_buf: bool,
    ext_aniso: bool,
    max_aniso: f32,
    hdr_float_supported: bool,

    // Programs & UBOs
    programs: GlPrograms,
    uniform_ubo: gl::GLuint,
    lights_ubo: gl::GLuint,

    // Fullscreen triangle & HUD VAOs/VBOs
    fs_vao: gl::GLuint,
    fs_vbo: gl::GLuint,
    hud_vao: gl::GLuint,
    hud_corner_vbo: gl::GLuint,
    hud_inst_vbo: gl::GLuint,
    hud_inst_cap: usize,

    // Per-pass dynamic instance VBOs & 48 procedural meshes (0..44 MeshId + 44..48 grass)
    pass_vbos: [gl::GLuint; 5],
    pass_caps: [usize; 5],
    meshes: Vec<GlMesh>,

    // Procedural PBR & font textures
    noise_tex: gl::GLuint,
    detail_tex: gl::GLuint,
    ground_tex: gl::GLuint,
    font_tex: gl::GLuint,

    // Shadow depth + size-dependent HDR & 3-level Kawase bloom targets
    shadow_tex: gl::GLuint,
    shadow_fbo: gl::GLuint,
    hdr_tex: gl::GLuint,
    depth_rb: gl::GLuint,
    hdr_fbo: gl::GLuint,
    bloom_tex: [gl::GLuint; 3],
    bloom_fbo: [gl::GLuint; 3],
    bloom_sizes: [(i32, i32); 3],
}

#[cfg(target_os = "android")]
unsafe fn set_tex_params(wrap: gl::GLint, min_f: gl::GLint, mag_f: gl::GLint) {
    unsafe {
        gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_WRAP_S, wrap);
        gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_WRAP_T, wrap);
        gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_MIN_FILTER, min_f);
        gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_MAG_FILTER, mag_f);
    }
}

#[cfg(target_os = "android")]
unsafe fn create_stream_ubo(bytes: usize, binding: gl::GLuint) -> gl::GLuint {
    let mut buf = 0u32;
    unsafe {
        gl::glGenBuffers(1, &mut buf);
        gl::glBindBuffer(gl::GL_UNIFORM_BUFFER, buf);
        gl::glBufferData(
            gl::GL_UNIFORM_BUFFER,
            bytes as gl::GLsizeiptr,
            ptr::null(),
            gl::GL_STREAM_DRAW,
        );
        gl::glBindBufferBase(gl::GL_UNIFORM_BUFFER, binding, buf);
    }
    buf
}

#[cfg(target_os = "android")]
unsafe fn orphan_and_upload(
    target: gl::GLenum,
    buf: gl::GLuint,
    cap_bytes: usize,
    data_bytes: usize,
    ptr: *const c_void,
) {
    unsafe {
        gl::glBindBuffer(target, buf);
        gl::glBufferData(
            target,
            cap_bytes as gl::GLsizeiptr,
            ptr::null(),
            gl::GL_STREAM_DRAW,
        );
        gl::glBufferSubData(target, 0, data_bytes as gl::GLsizeiptr, ptr);
    }
}

#[cfg(target_os = "android")]
impl Gles3Renderer {
    /// Creates an uninitialized renderer state (`perf_mode = true` by default on Android).
    /// Call [`Self::on_surface_created`] once an OpenGL ES 3.0 EGL context is current.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width: width.max(1) as i32,
            height: height.max(1) as i32,
            perf_mode: true,
            shadow_size: SHADOW_SIZE_PERF,
            surface_ready: false,
            ext_float_buf: false,
            ext_aniso: false,
            max_aniso: 1.0,
            hdr_float_supported: false,
            programs: GlPrograms::default(),
            uniform_ubo: 0,
            lights_ubo: 0,
            fs_vao: 0,
            fs_vbo: 0,
            hud_vao: 0,
            hud_corner_vbo: 0,
            hud_inst_vbo: 0,
            hud_inst_cap: 0,
            pass_vbos: [0; 5],
            pass_caps: [0; 5],
            meshes: Vec::new(),
            noise_tex: 0,
            detail_tex: 0,
            ground_tex: 0,
            font_tex: 0,
            shadow_tex: 0,
            shadow_fbo: 0,
            hdr_tex: 0,
            depth_rb: 0,
            hdr_fbo: 0,
            bloom_tex: [0; 3],
            bloom_fbo: [0; 3],
            bloom_sizes: [(1, 1); 3],
        }
    }

    #[inline]
    pub const fn perf_mode(&self) -> bool {
        self.perf_mode
    }

    #[inline]
    pub const fn is_surface_ready(&self) -> bool {
        self.surface_ready
    }

    /// Resets all cached GL object IDs without calling `glDelete*` (safe after EGL context loss).
    fn clear_handles_after_context_loss(&mut self) {
        self.surface_ready = false;
        self.programs = GlPrograms::default();
        self.uniform_ubo = 0;
        self.lights_ubo = 0;
        self.fs_vao = 0;
        self.fs_vbo = 0;
        self.hud_vao = 0;
        self.hud_corner_vbo = 0;
        self.hud_inst_vbo = 0;
        self.hud_inst_cap = 0;
        self.pass_vbos = [0; 5];
        self.pass_caps = [0; 5];
        self.meshes.clear();
        self.noise_tex = 0;
        self.detail_tex = 0;
        self.ground_tex = 0;
        self.font_tex = 0;
        self.shadow_tex = 0;
        self.shadow_fbo = 0;
        self.hdr_tex = 0;
        self.depth_rb = 0;
        self.hdr_fbo = 0;
        self.bloom_tex = [0; 3];
        self.bloom_fbo = [0; 3];
        self.bloom_sizes = [(1, 1); 3];
    }

    /// Initializes or fully rebuilds all OpenGL ES 3.0 GPU resources on the current EGL context.
    ///
    /// Safe to invoke repeatedly across Android `GLSurfaceView.Renderer.onSurfaceCreated()`
    /// callbacks after EGL context loss or app resume.
    #[inline(never)]
    pub fn on_surface_created(&mut self, meshes: &[MeshData]) -> Result<(), String> {
        self.clear_handles_after_context_loss();
        self.probe_extensions();

        self.programs = build_programs()?;
        self.sync_perf_mode_uniforms();

        unsafe {
            self.uniform_ubo = create_stream_ubo(UNIFORMS_BYTES, 0);
            self.lights_ubo = create_stream_ubo(LIGHTS_BYTES, 1);
            gl::glBindBuffer(gl::GL_UNIFORM_BUFFER, 0);

            // Fullscreen triangle VAO/VBO
            let fs_verts: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
            gl::glGenVertexArrays(1, &mut self.fs_vao);
            gl::glGenBuffers(1, &mut self.fs_vbo);
            gl::glBindVertexArray(self.fs_vao);
            gl::glBindBuffer(gl::GL_ARRAY_BUFFER, self.fs_vbo);
            gl::glBufferData(
                gl::GL_ARRAY_BUFFER,
                size_of::<[f32; 6]>() as gl::GLsizeiptr,
                fs_verts.as_ptr().cast(),
                gl::GL_STATIC_DRAW,
            );
            gl::glEnableVertexAttribArray(0);
            gl::glVertexAttribPointer(0, 2, gl::GL_FLOAT, gl::GL_FALSE, 8, ptr::null());

            // HUD instanced quad VAO + static corner VBO + dynamic HudQuad VBO
            let hud_corners: [f32; 12] =
                [0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
            gl::glGenVertexArrays(1, &mut self.hud_vao);
            gl::glGenBuffers(1, &mut self.hud_corner_vbo);
            gl::glGenBuffers(1, &mut self.hud_inst_vbo);

            gl::glBindVertexArray(self.hud_vao);
            gl::glBindBuffer(gl::GL_ARRAY_BUFFER, self.hud_corner_vbo);
            gl::glBufferData(
                gl::GL_ARRAY_BUFFER,
                size_of::<[f32; 12]>() as gl::GLsizeiptr,
                hud_corners.as_ptr().cast(),
                gl::GL_STATIC_DRAW,
            );
            gl::glEnableVertexAttribArray(0);
            gl::glVertexAttribPointer(0, 2, gl::GL_FLOAT, gl::GL_FALSE, 8, ptr::null());
            gl::glVertexAttribDivisor(0, 0);

            let initial_hud_bytes = 2048 * HUD_QUAD_STRIDE;
            gl::glBindBuffer(gl::GL_ARRAY_BUFFER, self.hud_inst_vbo);
            gl::glBufferData(
                gl::GL_ARRAY_BUFFER,
                initial_hud_bytes as gl::GLsizeiptr,
                ptr::null(),
                gl::GL_STREAM_DRAW,
            );
            self.hud_inst_cap = initial_hud_bytes;
            for i in 0..4u32 {
                let loc = 1 + i;
                gl::glEnableVertexAttribArray(loc);
                gl::glVertexAttribPointer(
                    loc,
                    4,
                    gl::GL_FLOAT,
                    gl::GL_FALSE,
                    HUD_QUAD_STRIDE as gl::GLsizei,
                    ((i as usize) * 16) as *const c_void,
                );
                gl::glVertexAttribDivisor(loc, 1);
            }
            gl::glBindVertexArray(0);
            gl::glBindBuffer(gl::GL_ARRAY_BUFFER, 0);

            gl::glGenBuffers(5, self.pass_vbos.as_mut_ptr());
            self.pass_caps = [0; 5];
        }

        self.upload_textures();
        self.upload_all_meshes(meshes);

        let target_shadow = if self.perf_mode {
            SHADOW_SIZE_PERF
        } else {
            SHADOW_SIZE_HIGH
        };
        self.create_shadow_target(target_shadow)?;
        self.create_size_dependent_targets(self.width, self.height)?;

        unsafe {
            gl::glFrontFace(gl::GL_CCW);
            gl::glCullFace(gl::GL_BACK);
            gl::glDisable(gl::GL_CULL_FACE);
            gl::glClearDepthf(1.0);
            gl::glClearColor(0.0, 0.0, 0.0, 1.0);
        }

        self.surface_ready = true;
        Ok(())
    }

    /// Updates viewport dimensions and recreates size-dependent HDR/bloom FBOs when needed.
    #[inline(never)]
    pub fn on_surface_changed(&mut self, width: u32, height: u32) -> Result<(), String> {
        let w = width.max(1) as i32;
        let h = height.max(1) as i32;
        if !self.surface_ready {
            self.width = w;
            self.height = h;
            return Ok(());
        }
        if w == self.width && h == self.height && self.hdr_fbo != 0 {
            return Ok(());
        }
        self.create_size_dependent_targets(w, h)
    }

    /// Switches between `PERF` (`1024x1024` 4-tap PCF shadows, bloom bypassed, `0.55x` grass fade)
    /// and `HIGH` (`2048x2048` 12-tap Vogel PCF shadows, 3-level Kawase bloom, full grass fade).
    #[inline(never)]
    pub fn set_perf_mode(&mut self, enabled: bool) {
        let next_shadow = if enabled {
            SHADOW_SIZE_PERF
        } else {
            SHADOW_SIZE_HIGH
        };
        if enabled == self.perf_mode && self.shadow_size == next_shadow {
            return;
        }
        self.perf_mode = enabled;
        if !self.surface_ready {
            self.shadow_size = next_shadow;
            return;
        }
        self.sync_perf_mode_uniforms();
        if self.shadow_size != next_shadow {
            self.unbind_sampler_units();
            let _ = self.create_shadow_target(next_shadow);
        }
    }

    /// Uploads all procedural meshes (`0..44` scene + `44..48` grass).
    #[inline(never)]
    pub fn upload_all_meshes(&mut self, meshes: &[MeshData]) {
        self.meshes.resize(meshes.len(), GlMesh::default());
        for (id, data) in meshes.iter().enumerate() {
            self.upload_mesh(id, data);
        }
    }

    /// Uploads or hot-swaps a single procedural mesh (`0 = Terrain`, `23 = PlanetSphere`, etc.).
    #[inline(never)]
    pub fn upload_mesh(&mut self, id: usize, data: &MeshData) {
        if id >= self.meshes.len() {
            self.meshes.resize(id + 1, GlMesh::default());
        }
        let prev = self.meshes[id];
        unsafe {
            if prev.vao != 0 {
                gl::glDeleteVertexArrays(1, &prev.vao);
            }
            if prev.vbo != 0 {
                gl::glDeleteBuffers(1, &prev.vbo);
            }
            if prev.ibo != 0 {
                gl::glDeleteBuffers(1, &prev.ibo);
            }
        }
        self.meshes[id] = GlMesh::default();

        if data.vertices.is_empty() || data.indices.is_empty() {
            return;
        }

        let mut vao = 0u32;
        let mut vbo = 0u32;
        let mut ibo = 0u32;
        unsafe {
            gl::glGenVertexArrays(1, &mut vao);
            gl::glGenBuffers(1, &mut vbo);
            gl::glGenBuffers(1, &mut ibo);

            gl::glBindVertexArray(vao);
            gl::glBindBuffer(gl::GL_ARRAY_BUFFER, vbo);
            gl::glBufferData(
                gl::GL_ARRAY_BUFFER,
                (data.vertices.len() * VERTEX_STRIDE) as gl::GLsizeiptr,
                data.vertices.as_ptr().cast(),
                gl::GL_STATIC_DRAW,
            );

            let stride = VERTEX_STRIDE as gl::GLsizei;
            for (loc, comps, off) in [(0u32, 3, 0usize), (1, 3, 12), (2, 2, 24), (3, 4, 32)] {
                gl::glEnableVertexAttribArray(loc);
                gl::glVertexAttribPointer(
                    loc,
                    comps,
                    gl::GL_FLOAT,
                    gl::GL_FALSE,
                    stride,
                    off as *const _,
                );
            }
            for loc in 4..=9u32 {
                gl::glEnableVertexAttribArray(loc);
                gl::glVertexAttribDivisor(loc, 1);
            }

            gl::glBindBuffer(gl::GL_ELEMENT_ARRAY_BUFFER, ibo);
            gl::glBufferData(
                gl::GL_ELEMENT_ARRAY_BUFFER,
                (data.indices.len() * size_of::<u32>()) as gl::GLsizeiptr,
                data.indices.as_ptr().cast(),
                gl::GL_STATIC_DRAW,
            );

            gl::glBindVertexArray(0);
            gl::glBindBuffer(gl::GL_ARRAY_BUFFER, 0);
            gl::glBindBuffer(gl::GL_ELEMENT_ARRAY_BUFFER, 0);
        }

        self.meshes[id] = GlMesh {
            vao,
            vbo,
            ibo,
            index_count: data.indices.len() as i32,
        };
    }

    /// Executes the full 5-pass OpenGL ES 3.0 frame directly on the current EGL surface.
    #[inline(never)]
    pub fn render_frame(&mut self, frame: &Gles3FrameData<'_>) -> Gles3Stats {
        if !self.surface_ready || self.hdr_fbo == 0 {
            return Gles3Stats::default();
        }

        let mut draw_calls = 0u32;
        let shadow_fade = frame.uniforms.sun_dir[3];

        unsafe {
            // 0. Orphan & upload FrameUniforms UBO + PointLights UBO (eliminates GPU sync stalls)
            orphan_and_upload(
                gl::GL_UNIFORM_BUFFER,
                self.uniform_ubo,
                UNIFORMS_BYTES,
                UNIFORMS_BYTES,
                ptr::from_ref(frame.uniforms).cast(),
            );
            if !frame.lights.is_empty() {
                let count = frame.lights.len().min(32);
                orphan_and_upload(
                    gl::GL_UNIFORM_BUFFER,
                    self.lights_ubo,
                    LIGHTS_BYTES,
                    count * size_of::<PointLight>(),
                    frame.lights.as_ptr().cast(),
                );
            }
            gl::glBindBuffer(gl::GL_UNIFORM_BUFFER, 0);
        }

        let range_slice = |(start, len): (usize, usize)| -> &[GpuInstance] {
            if len > 0 {
                &frame.staged_instances[start..start + len]
            } else {
                &[]
            }
        };

        let shadow_count = if shadow_fade > 0.01 {
            self.upload_pass_instances(PASS_SHADOW, range_slice(frame.shadow_range))
        } else {
            0
        };
        let opaque_count = self.upload_pass_instances(PASS_OPAQUE, range_slice(frame.opaque_range));
        let grass_count = self.upload_pass_instances_raw(
            PASS_GRASS,
            frame.grass_instances.as_ptr().cast(),
            frame.grass_instances.len(),
        );
        let transparent_count =
            self.upload_pass_instances(PASS_TRANSPARENT, range_slice(frame.transparent_range));
        let additive_count =
            self.upload_pass_instances(PASS_ADDITIVE, range_slice(frame.additive_range));
        let total_instances =
            (opaque_count + grass_count + transparent_count + additive_count) as u32;

        // Prevent texture/FBO feedback hazards before shadow pass
        self.unbind_sampler_units();

        unsafe {
            // Pass 1: Directional Shadow Map (2048 HIGH / 1024 PERF DEPTH_COMPONENT24)
            if shadow_fade > 0.01 && self.shadow_fbo != 0 {
                gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, self.shadow_fbo);
                gl::glViewport(0, 0, self.shadow_size, self.shadow_size);
                gl::glColorMask(gl::GL_FALSE, gl::GL_FALSE, gl::GL_FALSE, gl::GL_FALSE);
                gl::glEnable(gl::GL_DEPTH_TEST);
                gl::glDepthFunc(gl::GL_LEQUAL);
                gl::glDepthMask(gl::GL_TRUE);
                gl::glDisable(gl::GL_BLEND);
                gl::glDisable(gl::GL_CULL_FACE);
                gl::glClear(gl::GL_DEPTH_BUFFER_BIT);

                if shadow_count > 0 {
                    gl::glEnable(gl::GL_POLYGON_OFFSET_FILL);
                    gl::glPolygonOffset(2.5, 2.0);
                    gl::glUseProgram(self.programs.shadow);
                    draw_calls += self.draw_pass_batches(
                        PASS_SHADOW,
                        frame.shadow_batches,
                        frame.shadow_range.0,
                        true,
                    );
                    gl::glDisable(gl::GL_POLYGON_OFFSET_FILL);
                }
                gl::glColorMask(gl::GL_TRUE, gl::GL_TRUE, gl::GL_TRUE, gl::GL_TRUE);
            }

            // Pass 2: Main HDR Offscreen Scene (Opaque -> Grass -> Sky @ z=1.0 -> Transparent -> Additive)
            gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, self.hdr_fbo);
            gl::glViewport(0, 0, self.width, self.height);
            gl::glDepthMask(gl::GL_TRUE);
            gl::glDisable(gl::GL_BLEND);
            gl::glDisable(gl::GL_CULL_FACE);
            gl::glClear(gl::GL_COLOR_BUFFER_BIT | gl::GL_DEPTH_BUFFER_BIT);

            // 2a. Opaque PBR (discard-free -> full Hardware Early-Z!) + 2b. Dedicated Lean Grass
            if opaque_count > 0 || grass_count > 0 {
                gl::glEnable(gl::GL_DEPTH_TEST);
                gl::glDepthFunc(gl::GL_LEQUAL);
                gl::glDepthMask(gl::GL_TRUE);
                gl::glDisable(gl::GL_BLEND);
                gl::glDisable(gl::GL_CULL_FACE);
                for (u, tex) in [
                    self.shadow_tex,
                    self.noise_tex,
                    self.detail_tex,
                    self.ground_tex,
                ]
                .into_iter()
                .enumerate()
                {
                    gl::glActiveTexture(gl::GL_TEXTURE0 + u as u32);
                    gl::glBindTexture(gl::GL_TEXTURE_2D, tex);
                }

                if opaque_count > 0 {
                    gl::glUseProgram(self.programs.opaque);
                    draw_calls += self.draw_pass_batches(
                        PASS_OPAQUE,
                        frame.opaque_batches,
                        frame.opaque_range.0,
                        true,
                    );
                }
                if grass_count > 0 {
                    gl::glDisable(gl::GL_CULL_FACE);
                    gl::glUseProgram(self.programs.grass);
                    draw_calls += self.draw_pass_batches(PASS_GRASS, frame.grass_batches, 0, false);
                }
            }

            // 2c. Sky Dome LAST at NDC z = +1.0 (depth = 1.0, LEQUAL -> Early-Z skips ~70% occluded sky!)
            gl::glEnable(gl::GL_DEPTH_TEST);
            gl::glDepthFunc(gl::GL_LEQUAL);
            gl::glDepthMask(gl::GL_FALSE);
            gl::glDisable(gl::GL_BLEND);
            gl::glDisable(gl::GL_CULL_FACE);
            gl::glUseProgram(self.programs.sky);
            gl::glActiveTexture(gl::GL_TEXTURE0);
            gl::glBindTexture(gl::GL_TEXTURE_2D, self.noise_tex);
            gl::glActiveTexture(gl::GL_TEXTURE0 + 1);
            gl::glBindTexture(gl::GL_TEXTURE_2D, self.detail_tex);
            gl::glBindVertexArray(self.fs_vao);
            gl::glDrawArrays(gl::GL_TRIANGLES, 0, 3);
            gl::glBindVertexArray(0);
            draw_calls += 1;

            // 2d. Back-to-Front Sorted Transparent Pass (Clouds, Shield Domes, Weather)
            if transparent_count > 0 {
                gl::glEnable(gl::GL_DEPTH_TEST);
                gl::glDepthFunc(gl::GL_LEQUAL);
                gl::glDepthMask(gl::GL_FALSE);
                gl::glEnable(gl::GL_BLEND);
                gl::glBlendEquation(gl::GL_FUNC_ADD);
                gl::glBlendFuncSeparate(
                    gl::GL_SRC_ALPHA,
                    gl::GL_ONE_MINUS_SRC_ALPHA,
                    gl::GL_ONE,
                    gl::GL_ONE_MINUS_SRC_ALPHA,
                );
                gl::glDisable(gl::GL_CULL_FACE);
                gl::glUseProgram(self.programs.transparent);
                gl::glActiveTexture(gl::GL_TEXTURE0);
                gl::glBindTexture(gl::GL_TEXTURE_2D, self.noise_tex);
                draw_calls += self.draw_pass_batches(
                    PASS_TRANSPARENT,
                    frame.transparent_batches,
                    frame.transparent_range.0,
                    false,
                );
            }

            // 2e. Additive HDR Glow Pass (Blaster Bolts, Plumes, Beacons, Explosions)
            if additive_count > 0 {
                gl::glEnable(gl::GL_DEPTH_TEST);
                gl::glDepthFunc(gl::GL_LEQUAL);
                gl::glDepthMask(gl::GL_FALSE);
                gl::glEnable(gl::GL_BLEND);
                gl::glBlendEquation(gl::GL_FUNC_ADD);
                gl::glBlendFuncSeparate(gl::GL_SRC_ALPHA, gl::GL_ONE, gl::GL_ZERO, gl::GL_ONE);
                gl::glDisable(gl::GL_CULL_FACE);
                gl::glUseProgram(self.programs.additive);
                draw_calls += self.draw_pass_batches(
                    PASS_ADDITIVE,
                    frame.additive_batches,
                    frame.additive_range.0,
                    false,
                );
            }

            // Mobile TBDR optimization: discard hdr_fbo depth attachment (never read after Pass 2)
            let depth_att = gl::GL_DEPTH_ATTACHMENT;
            gl::glInvalidateFramebuffer(gl::GL_FRAMEBUFFER, 1, &depth_att);

            // Pass 3: 3-Level Kawase HDR Bloom Pyramid (bypassed in PERF mode)
            self.unbind_sampler_units();
            gl::glDisable(gl::GL_DEPTH_TEST);
            gl::glDepthMask(gl::GL_FALSE);
            gl::glBindVertexArray(self.fs_vao);

            if !self.perf_mode {
                let draw_bloom =
                    |fbo: gl::GLuint, (w, h): (i32, i32), prog: gl::GLuint, tex: gl::GLuint| {
                        gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, fbo);
                        gl::glViewport(0, 0, w, h);
                        gl::glUseProgram(prog);
                        gl::glActiveTexture(gl::GL_TEXTURE0);
                        gl::glBindTexture(gl::GL_TEXTURE_2D, tex);
                        gl::glDrawArrays(gl::GL_TRIANGLES, 0, 3);
                    };

                gl::glDisable(gl::GL_BLEND);
                draw_bloom(
                    self.bloom_fbo[0],
                    self.bloom_sizes[0],
                    self.programs.bloom_extract,
                    self.hdr_tex,
                );
                draw_bloom(
                    self.bloom_fbo[1],
                    self.bloom_sizes[1],
                    self.programs.bloom_down,
                    self.bloom_tex[0],
                );
                draw_bloom(
                    self.bloom_fbo[2],
                    self.bloom_sizes[2],
                    self.programs.bloom_down,
                    self.bloom_tex[1],
                );

                gl::glEnable(gl::GL_BLEND);
                gl::glBlendEquation(gl::GL_FUNC_ADD);
                gl::glBlendFuncSeparate(gl::GL_ONE, gl::GL_ONE, gl::GL_ONE, gl::GL_ONE);
                draw_bloom(
                    self.bloom_fbo[1],
                    self.bloom_sizes[1],
                    self.programs.bloom_up,
                    self.bloom_tex[2],
                );
                draw_bloom(
                    self.bloom_fbo[0],
                    self.bloom_sizes[0],
                    self.programs.bloom_up,
                    self.bloom_tex[1],
                );
                draw_calls += 5;
            }

            // Pass 4: ACES Filmic Composite -> Default Framebuffer (0)
            gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, 0);
            gl::glViewport(0, 0, self.width, self.height);
            gl::glDisable(gl::GL_BLEND);
            gl::glUseProgram(self.programs.composite);
            gl::glActiveTexture(gl::GL_TEXTURE0);
            gl::glBindTexture(gl::GL_TEXTURE_2D, self.hdr_tex);
            gl::glActiveTexture(gl::GL_TEXTURE0 + 1);
            gl::glBindTexture(gl::GL_TEXTURE_2D, self.bloom_tex[0]);
            gl::glDrawArrays(gl::GL_TRIANGLES, 0, 3);
            gl::glBindVertexArray(0);
            draw_calls += 1;

            // Pass 5: Single-Draw-Call Instanced 2D Tactical GPU HUD (same unbroken FBO 0 TBDR pass)
            if !frame.hud_quads.is_empty() {
                let hud_bytes = frame.hud_quads.len() * HUD_QUAD_STRIDE;
                if hud_bytes > self.hud_inst_cap {
                    self.hud_inst_cap = hud_bytes.max(2048 * HUD_QUAD_STRIDE);
                }
                orphan_and_upload(
                    gl::GL_ARRAY_BUFFER,
                    self.hud_inst_vbo,
                    self.hud_inst_cap,
                    hud_bytes,
                    frame.hud_quads.as_ptr().cast(),
                );
                gl::glBindBuffer(gl::GL_ARRAY_BUFFER, 0);

                gl::glEnable(gl::GL_BLEND);
                gl::glBlendEquation(gl::GL_FUNC_ADD);
                gl::glBlendFuncSeparate(
                    gl::GL_SRC_ALPHA,
                    gl::GL_ONE_MINUS_SRC_ALPHA,
                    gl::GL_ONE,
                    gl::GL_ONE_MINUS_SRC_ALPHA,
                );
                gl::glUseProgram(self.programs.hud);
                gl::glActiveTexture(gl::GL_TEXTURE0);
                gl::glBindTexture(gl::GL_TEXTURE_2D, self.font_tex);
                gl::glBindVertexArray(self.hud_vao);
                gl::glDrawArraysInstanced(gl::GL_TRIANGLES, 0, 6, frame.hud_quads.len() as i32);
                gl::glBindVertexArray(0);
                draw_calls += 1;
            }

            // Mobile TBDR optimization: invalidate dead HDR & bloom color attachments AFTER
            // Pass 4 + Pass 5 finish on FBO 0 (never invalidate shadow_fbo or default FBO 0!).
            self.unbind_sampler_units();
            let color_att = gl::GL_COLOR_ATTACHMENT0;
            gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, self.hdr_fbo);
            gl::glInvalidateFramebuffer(gl::GL_FRAMEBUFFER, 1, &color_att);
            if !self.perf_mode {
                for &bfbo in &self.bloom_fbo {
                    gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, bfbo);
                    gl::glInvalidateFramebuffer(gl::GL_FRAMEBUFFER, 1, &color_att);
                }
            }
            gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, 0);
            gl::glUseProgram(0);
        }

        Gles3Stats {
            draw_calls,
            instances: total_instances,
        }
    }

    fn probe_extensions(&mut self) {
        self.ext_float_buf = false;
        self.ext_aniso = false;
        self.max_aniso = 1.0;

        let mut num_ext: gl::GLint = 0;
        unsafe {
            gl::glGetIntegerv(gl::GL_NUM_EXTENSIONS, &mut num_ext);
            for i in 0..num_ext.max(0) as u32 {
                let ptr = gl::glGetStringi(gl::GL_EXTENSIONS, i);
                if ptr.is_null() {
                    continue;
                }
                if let Ok(name) = CStr::from_ptr(ptr.cast::<c_char>()).to_str() {
                    if name == "GL_EXT_color_buffer_float"
                        || name == "GL_EXT_color_buffer_half_float"
                    {
                        self.ext_float_buf = true;
                    } else if name == "GL_EXT_texture_filter_anisotropic" {
                        self.ext_aniso = true;
                    }
                }
            }
            if self.ext_aniso {
                let mut max_a: f32 = 1.0;
                gl::glGetFloatv(gl::GL_MAX_TEXTURE_MAX_ANISOTROPY_EXT, &mut max_a);
                self.max_aniso = max_a.clamp(1.0, 8.0);
            }
        }
    }

    fn sync_perf_mode_uniforms(&self) {
        let val = if self.perf_mode { 1.0f32 } else { 0.0f32 };
        unsafe {
            for &(prog, loc) in &self.programs.perf_locs {
                if prog != 0 && loc >= 0 {
                    gl::glUseProgram(prog);
                    gl::glUniform1f(loc, val);
                }
            }
            gl::glUseProgram(0);
        }
    }

    fn upload_textures(&mut self) {
        let baked = bake_procedural_textures();
        let dim = TEX_DIM as gl::GLsizei;

        let upload_rgba = |bytes: &[u8], ext_aniso: bool, max_aniso: f32| -> gl::GLuint {
            let mut tex = 0u32;
            unsafe {
                gl::glGenTextures(1, &mut tex);
                gl::glBindTexture(gl::GL_TEXTURE_2D, tex);
                gl::glPixelStorei(gl::GL_UNPACK_ALIGNMENT, 4);
                gl::glTexImage2D(
                    gl::GL_TEXTURE_2D,
                    0,
                    gl::GL_RGBA8,
                    dim,
                    dim,
                    0,
                    gl::GL_RGBA,
                    gl::GL_UNSIGNED_BYTE,
                    bytes.as_ptr().cast(),
                );
                gl::glGenerateMipmap(gl::GL_TEXTURE_2D);
                set_tex_params(gl::GL_REPEAT, gl::GL_LINEAR_MIPMAP_LINEAR, gl::GL_LINEAR);
                if ext_aniso && max_aniso > 1.0 {
                    gl::glTexParameterf(
                        gl::GL_TEXTURE_2D,
                        gl::GL_TEXTURE_MAX_ANISOTROPY_EXT,
                        max_aniso,
                    );
                }
            }
            tex
        };

        self.noise_tex = upload_rgba(&baked.noise, self.ext_aniso, self.max_aniso);
        self.detail_tex = upload_rgba(&baked.detail, self.ext_aniso, self.max_aniso);
        self.ground_tex = upload_rgba(&baked.ground, self.ext_aniso, self.max_aniso);
        drop(baked);

        let font = build_font_atlas();
        let mut font_tex = 0u32;
        unsafe {
            gl::glGenTextures(1, &mut font_tex);
            gl::glBindTexture(gl::GL_TEXTURE_2D, font_tex);
            gl::glPixelStorei(gl::GL_UNPACK_ALIGNMENT, 1);
            gl::glTexImage2D(
                gl::GL_TEXTURE_2D,
                0,
                gl::GL_R8,
                ATLAS_WIDTH as gl::GLsizei,
                ATLAS_HEIGHT as gl::GLsizei,
                0,
                gl::GL_RED,
                gl::GL_UNSIGNED_BYTE,
                font.as_ptr().cast(),
            );
            set_tex_params(gl::GL_CLAMP_TO_EDGE, gl::GL_NEAREST, gl::GL_NEAREST);
            gl::glPixelStorei(gl::GL_UNPACK_ALIGNMENT, 4);
            gl::glBindTexture(gl::GL_TEXTURE_2D, 0);
        }
        self.font_tex = font_tex;
    }

    fn destroy_shadow_target(&mut self) {
        unsafe {
            if self.shadow_fbo != 0 {
                gl::glDeleteFramebuffers(1, &self.shadow_fbo);
                self.shadow_fbo = 0;
            }
            if self.shadow_tex != 0 {
                gl::glDeleteTextures(1, &self.shadow_tex);
                self.shadow_tex = 0;
            }
        }
    }

    fn create_shadow_target(&mut self, size: i32) -> Result<(), String> {
        self.destroy_shadow_target();
        let mut tex = 0u32;
        let mut fbo = 0u32;
        unsafe {
            gl::glGenTextures(1, &mut tex);
            gl::glBindTexture(gl::GL_TEXTURE_2D, tex);
            gl::glTexImage2D(
                gl::GL_TEXTURE_2D,
                0,
                gl::GL_DEPTH_COMPONENT24,
                size,
                size,
                0,
                gl::GL_DEPTH_COMPONENT,
                gl::GL_UNSIGNED_INT,
                ptr::null(),
            );
            set_tex_params(gl::GL_CLAMP_TO_EDGE, gl::GL_LINEAR, gl::GL_LINEAR);
            gl::glTexParameteri(
                gl::GL_TEXTURE_2D,
                gl::GL_TEXTURE_COMPARE_MODE,
                gl::GL_COMPARE_REF_TO_TEXTURE,
            );
            gl::glTexParameteri(
                gl::GL_TEXTURE_2D,
                gl::GL_TEXTURE_COMPARE_FUNC,
                gl::GL_LEQUAL as gl::GLint,
            );
            gl::glBindTexture(gl::GL_TEXTURE_2D, 0);

            gl::glGenFramebuffers(1, &mut fbo);
            gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, fbo);
            gl::glFramebufferTexture2D(
                gl::GL_FRAMEBUFFER,
                gl::GL_DEPTH_ATTACHMENT,
                gl::GL_TEXTURE_2D,
                tex,
                0,
            );
            let none = gl::GL_NONE;
            gl::glDrawBuffers(1, &none);
            gl::glReadBuffer(gl::GL_NONE);
            let status = gl::glCheckFramebufferStatus(gl::GL_FRAMEBUFFER);
            if status != gl::GL_FRAMEBUFFER_COMPLETE {
                gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, 0);
                gl::glDeleteFramebuffers(1, &fbo);
                gl::glDeleteTextures(1, &tex);
                return Err(format!("GLES3 shadow FBO incomplete: 0x{status:x}"));
            }
            gl::glClearDepthf(1.0);
            gl::glClear(gl::GL_DEPTH_BUFFER_BIT);
            gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, 0);
        }

        self.shadow_tex = tex;
        self.shadow_fbo = fbo;
        self.shadow_size = size;
        Ok(())
    }

    fn destroy_size_dependent_targets(&mut self) {
        unsafe {
            if self.hdr_fbo != 0 {
                gl::glDeleteFramebuffers(1, &self.hdr_fbo);
                self.hdr_fbo = 0;
            }
            if self.hdr_tex != 0 {
                gl::glDeleteTextures(1, &self.hdr_tex);
                self.hdr_tex = 0;
            }
            if self.depth_rb != 0 {
                gl::glDeleteRenderbuffers(1, &self.depth_rb);
                self.depth_rb = 0;
            }
            for i in 0..3 {
                if self.bloom_fbo[i] != 0 {
                    gl::glDeleteFramebuffers(1, &self.bloom_fbo[i]);
                    self.bloom_fbo[i] = 0;
                }
                if self.bloom_tex[i] != 0 {
                    gl::glDeleteTextures(1, &self.bloom_tex[i]);
                    self.bloom_tex[i] = 0;
                }
            }
        }
    }

    fn create_color_tex(w: i32, h: i32, use_float: bool) -> gl::GLuint {
        let mut tex = 0u32;
        unsafe {
            gl::glGenTextures(1, &mut tex);
            gl::glBindTexture(gl::GL_TEXTURE_2D, tex);
            gl::glTexImage2D(
                gl::GL_TEXTURE_2D,
                0,
                if use_float {
                    gl::GL_RGBA16F
                } else {
                    gl::GL_RGBA8
                },
                w,
                h,
                0,
                gl::GL_RGBA,
                if use_float {
                    gl::GL_HALF_FLOAT
                } else {
                    gl::GL_UNSIGNED_BYTE
                },
                ptr::null(),
            );
            set_tex_params(gl::GL_CLAMP_TO_EDGE, gl::GL_LINEAR, gl::GL_LINEAR);
            gl::glBindTexture(gl::GL_TEXTURE_2D, 0);
        }
        tex
    }

    fn try_build_targets(&mut self, w: i32, h: i32, use_float: bool) -> bool {
        let hdr_tex = Self::create_color_tex(w, h, use_float);
        let mut depth_rb = 0u32;
        let mut hdr_fbo = 0u32;

        unsafe {
            gl::glGenRenderbuffers(1, &mut depth_rb);
            gl::glBindRenderbuffer(gl::GL_RENDERBUFFER, depth_rb);
            gl::glRenderbufferStorage(
                gl::GL_RENDERBUFFER,
                gl::GL_DEPTH_COMPONENT24 as gl::GLenum,
                w,
                h,
            );
            gl::glBindRenderbuffer(gl::GL_RENDERBUFFER, 0);

            gl::glGenFramebuffers(1, &mut hdr_fbo);
            gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, hdr_fbo);
            gl::glFramebufferTexture2D(
                gl::GL_FRAMEBUFFER,
                gl::GL_COLOR_ATTACHMENT0,
                gl::GL_TEXTURE_2D,
                hdr_tex,
                0,
            );
            gl::glFramebufferRenderbuffer(
                gl::GL_FRAMEBUFFER,
                gl::GL_DEPTH_ATTACHMENT,
                gl::GL_RENDERBUFFER,
                depth_rb,
            );
            let status = gl::glCheckFramebufferStatus(gl::GL_FRAMEBUFFER);
            gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, 0);
            if status != gl::GL_FRAMEBUFFER_COMPLETE {
                gl::glDeleteFramebuffers(1, &hdr_fbo);
                gl::glDeleteTextures(1, &hdr_tex);
                gl::glDeleteRenderbuffers(1, &depth_rb);
                return false;
            }
        }

        let b_sz = [
            ((w >> 1).max(1), (h >> 1).max(1)),
            ((w >> 2).max(1), (h >> 2).max(1)),
            ((w >> 3).max(1), (h >> 3).max(1)),
        ];
        let mut b_tex = [0u32; 3];
        let mut b_fbo = [0u32; 3];

        for i in 0..3 {
            b_tex[i] = Self::create_color_tex(b_sz[i].0, b_sz[i].1, use_float);
            unsafe {
                gl::glGenFramebuffers(1, &mut b_fbo[i]);
                gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, b_fbo[i]);
                gl::glFramebufferTexture2D(
                    gl::GL_FRAMEBUFFER,
                    gl::GL_COLOR_ATTACHMENT0,
                    gl::GL_TEXTURE_2D,
                    b_tex[i],
                    0,
                );
                let st = gl::glCheckFramebufferStatus(gl::GL_FRAMEBUFFER);
                gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, 0);
                if st != gl::GL_FRAMEBUFFER_COMPLETE {
                    gl::glDeleteFramebuffers(1, &hdr_fbo);
                    gl::glDeleteTextures(1, &hdr_tex);
                    gl::glDeleteRenderbuffers(1, &depth_rb);
                    for j in 0..=i {
                        if b_fbo[j] != 0 {
                            gl::glDeleteFramebuffers(1, &b_fbo[j]);
                        }
                        if b_tex[j] != 0 {
                            gl::glDeleteTextures(1, &b_tex[j]);
                        }
                    }
                    return false;
                }
            }
        }

        self.hdr_tex = hdr_tex;
        self.depth_rb = depth_rb;
        self.hdr_fbo = hdr_fbo;
        self.bloom_tex = b_tex;
        self.bloom_fbo = b_fbo;
        self.bloom_sizes = b_sz;
        self.hdr_float_supported = use_float;
        true
    }

    fn create_size_dependent_targets(&mut self, width: i32, height: i32) -> Result<(), String> {
        self.destroy_size_dependent_targets();
        let w = width.max(1);
        let h = height.max(1);
        self.width = w;
        self.height = h;

        if self.ext_float_buf && self.try_build_targets(w, h, true) {
            return Ok(());
        }
        if self.try_build_targets(w, h, false) {
            return Ok(());
        }
        Err("GLES3 failed to create offscreen HDR/RGBA8 render targets".to_string())
    }

    fn upload_pass_instances(&mut self, pass: usize, instances: &[GpuInstance]) -> usize {
        self.upload_pass_instances_raw(pass, instances.as_ptr().cast(), instances.len())
    }

    fn upload_pass_instances_raw(
        &mut self,
        pass: usize,
        ptr: *const c_void,
        count: usize,
    ) -> usize {
        if count == 0 {
            return 0;
        }
        let bytes = count * INSTANCE_STRIDE;
        if bytes > self.pass_caps[pass] {
            self.pass_caps[pass] = bytes.max(4096 * INSTANCE_STRIDE);
        }
        unsafe {
            orphan_and_upload(
                gl::GL_ARRAY_BUFFER,
                self.pass_vbos[pass],
                self.pass_caps[pass],
                bytes,
                ptr,
            );
        }
        count
    }

    fn draw_pass_batches(
        &self,
        pass: usize,
        batches: &[DrawBatch],
        range_base: usize,
        enable_backface_cull: bool,
    ) -> u32 {
        if batches.is_empty() {
            return 0;
        }
        let vbo = self.pass_vbos[pass];
        let mut draws = 0u32;
        let mut cull_enabled = false;
        let stride = INSTANCE_STRIDE as gl::GLsizei;
        unsafe {
            gl::glBindBuffer(gl::GL_ARRAY_BUFFER, vbo);
            for batch in batches {
                if batch.count == 0 {
                    continue;
                }
                let Some(mesh) = self.meshes.get(batch.mesh_idx) else {
                    continue;
                };
                if mesh.vao == 0 || mesh.index_count == 0 {
                    continue;
                }
                let want_cull = enable_backface_cull && is_mesh_backface_cullable(batch.mesh_idx);
                if want_cull != cull_enabled {
                    if want_cull {
                        gl::glEnable(gl::GL_CULL_FACE);
                    } else {
                        gl::glDisable(gl::GL_CULL_FACE);
                    }
                    cull_enabled = want_cull;
                }
                let base_byte = batch.start.saturating_sub(range_base) * INSTANCE_STRIDE;
                gl::glBindVertexArray(mesh.vao);
                for i in 0..6usize {
                    gl::glVertexAttribPointer(
                        4 + i as u32,
                        4,
                        gl::GL_FLOAT,
                        gl::GL_FALSE,
                        stride,
                        (base_byte + i * 16) as *const _,
                    );
                }
                gl::glDrawElementsInstanced(
                    gl::GL_TRIANGLES,
                    mesh.index_count,
                    gl::GL_UNSIGNED_INT,
                    ptr::null(),
                    batch.count as gl::GLsizei,
                );
                draws += 1;
            }
            if cull_enabled {
                gl::glDisable(gl::GL_CULL_FACE);
            }
            gl::glBindVertexArray(0);
            gl::glBindBuffer(gl::GL_ARRAY_BUFFER, 0);
        }
        draws
    }

    fn unbind_sampler_units(&self) {
        unsafe {
            for u in 0..4u32 {
                gl::glActiveTexture(gl::GL_TEXTURE0 + u);
                gl::glBindTexture(gl::GL_TEXTURE_2D, 0);
            }
        }
    }
}

#[cfg(target_os = "android")]
fn compile_shader(stage: gl::GLenum, parts: &[&str], label: &str) -> Result<gl::GLuint, String> {
    let shader = unsafe { gl::glCreateShader(stage) };
    if shader == 0 {
        return Err(format!("GLES3 glCreateShader failed for {label}"));
    }
    let mut ptrs = [ptr::null::<c_char>(); 8];
    let mut lens = [0 as gl::GLint; 8];
    debug_assert!(parts.len() <= ptrs.len());
    for (i, part) in parts.iter().enumerate() {
        ptrs[i] = part.as_ptr().cast::<c_char>();
        lens[i] = part.len() as gl::GLint;
    }
    unsafe {
        gl::glShaderSource(
            shader,
            parts.len() as gl::GLsizei,
            ptrs.as_ptr(),
            lens.as_ptr(),
        );
        gl::glCompileShader(shader);
        let mut status: gl::GLint = 0;
        gl::glGetShaderiv(shader, gl::GL_COMPILE_STATUS, &mut status);
        if status == 0 {
            let mut log_len: gl::GLint = 0;
            gl::glGetShaderiv(shader, gl::GL_INFO_LOG_LENGTH, &mut log_len);
            let mut buf = vec![0u8; log_len.max(1) as usize];
            let mut written: gl::GLsizei = 0;
            gl::glGetShaderInfoLog(
                shader,
                buf.len() as gl::GLsizei,
                &mut written,
                buf.as_mut_ptr().cast::<c_char>(),
            );
            gl::glDeleteShader(shader);
            let msg = core::str::from_utf8(&buf[..written.max(0) as usize])
                .unwrap_or("unknown shader compile error");
            return Err(format!("GLES3 shader compile error ({label}): {msg}"));
        }
    }
    Ok(shader)
}

#[cfg(target_os = "android")]
fn link_stage_program(vs: ShaderStage, fs: ShaderStage, label: &str) -> Result<gl::GLuint, String> {
    let vs_obj = compile_shader(gl::GL_VERTEX_SHADER, stage_parts(vs), label)?;
    let fs_obj = match compile_shader(gl::GL_FRAGMENT_SHADER, stage_parts(fs), label) {
        Ok(s) => s,
        Err(e) => {
            unsafe { gl::glDeleteShader(vs_obj) };
            return Err(e);
        }
    };
    let prog = unsafe { gl::glCreateProgram() };
    if prog == 0 {
        unsafe {
            gl::glDeleteShader(vs_obj);
            gl::glDeleteShader(fs_obj);
        }
        return Err(format!("GLES3 glCreateProgram failed for {label}"));
    }
    unsafe {
        gl::glAttachShader(prog, vs_obj);
        gl::glAttachShader(prog, fs_obj);
        gl::glLinkProgram(prog);
        gl::glDeleteShader(vs_obj);
        gl::glDeleteShader(fs_obj);

        let mut status: gl::GLint = 0;
        gl::glGetProgramiv(prog, gl::GL_LINK_STATUS, &mut status);
        if status == 0 {
            let mut log_len: gl::GLint = 0;
            gl::glGetProgramiv(prog, gl::GL_INFO_LOG_LENGTH, &mut log_len);
            let mut buf = vec![0u8; log_len.max(1) as usize];
            let mut written: gl::GLsizei = 0;
            gl::glGetProgramInfoLog(
                prog,
                buf.len() as gl::GLsizei,
                &mut written,
                buf.as_mut_ptr().cast::<c_char>(),
            );
            gl::glDeleteProgram(prog);
            let msg = core::str::from_utf8(&buf[..written.max(0) as usize])
                .unwrap_or("unknown link error");
            return Err(format!("GLES3 program link error ({label}): {msg}"));
        }
    }
    Ok(prog)
}

#[cfg(target_os = "android")]
fn bind_uniform_block(prog: gl::GLuint, name: &CStr, binding: gl::GLuint) {
    unsafe {
        let idx = gl::glGetUniformBlockIndex(prog, name.as_ptr());
        if idx != gl::GL_INVALID_INDEX {
            gl::glUniformBlockBinding(prog, idx, binding);
        }
    }
}

#[cfg(target_os = "android")]
fn build_programs() -> Result<GlPrograms, String> {
    use ShaderStage as S;
    let shadow = link_stage_program(S::VsShadow, S::FsShadow, "shadow")?;
    let sky = link_stage_program(S::VsSky, S::FsSky, "sky")?;
    let opaque = link_stage_program(S::VsScene, S::FsOpaque, "opaque")?;
    let grass = link_stage_program(S::VsScene, S::FsGrass, "grass")?;
    let transparent = link_stage_program(S::VsScene, S::FsTransparent, "transparent")?;
    let additive = link_stage_program(S::VsScene, S::FsAdditive, "additive")?;
    let bloom_extract = link_stage_program(S::VsFullscreen, S::FsBloomExtract, "bloom_extract")?;
    let bloom_down = link_stage_program(S::VsFullscreen, S::FsBloomDown, "bloom_down")?;
    let bloom_up = link_stage_program(S::VsFullscreen, S::FsBloomUp, "bloom_up")?;
    let composite = link_stage_program(S::VsFullscreen, S::FsComposite, "composite")?;
    let hud = link_stage_program(S::VsHud, S::FsHud, "hud")?;

    for prog in [
        shadow,
        sky,
        opaque,
        grass,
        transparent,
        additive,
        composite,
        hud,
    ] {
        bind_uniform_block(prog, c"FrameUniforms", 0);
    }
    for prog in [opaque, grass] {
        bind_uniform_block(prog, c"PointLights", 1);
    }

    let sampler_bindings: [(gl::GLuint, &[(&CStr, gl::GLint)]); 9] = [
        (sky, &[(c"u_noise_tex", 0), (c"u_detail_tex", 1)]),
        (
            opaque,
            &[
                (c"u_shadow_tex", 0),
                (c"u_noise_tex", 1),
                (c"u_detail_tex", 2),
                (c"u_ground_tex", 3),
            ],
        ),
        (
            grass,
            &[
                (c"u_shadow_tex", 0),
                (c"u_noise_tex", 1),
                (c"u_ground_tex", 3),
            ],
        ),
        (transparent, &[(c"u_noise_tex", 0)]),
        (bloom_extract, &[(c"u_src_tex", 0)]),
        (bloom_down, &[(c"u_src_tex", 0)]),
        (bloom_up, &[(c"u_src_tex", 0)]),
        (composite, &[(c"u_hdr_tex", 0), (c"u_bloom_tex", 1)]),
        (hud, &[(c"u_font_tex", 0)]),
    ];

    unsafe {
        for (prog, samplers) in sampler_bindings {
            gl::glUseProgram(prog);
            for &(name, unit) in samplers {
                let loc = gl::glGetUniformLocation(prog, name.as_ptr());
                if loc >= 0 {
                    gl::glUniform1i(loc, unit);
                }
            }
        }
        let perf_locs = [
            (
                opaque,
                gl::glGetUniformLocation(opaque, c"u_perf_mode".as_ptr()),
            ),
            (
                grass,
                gl::glGetUniformLocation(grass, c"u_perf_mode".as_ptr()),
            ),
            (
                transparent,
                gl::glGetUniformLocation(transparent, c"u_perf_mode".as_ptr()),
            ),
            (
                additive,
                gl::glGetUniformLocation(additive, c"u_perf_mode".as_ptr()),
            ),
            (
                composite,
                gl::glGetUniformLocation(composite, c"u_perf_mode".as_ptr()),
            ),
        ];
        gl::glUseProgram(0);

        Ok(GlPrograms {
            shadow,
            sky,
            opaque,
            grass,
            transparent,
            additive,
            bloom_extract,
            bloom_down,
            bloom_up,
            composite,
            hud,
            perf_locs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::glsl_es3::{SHADER_STAGE_COUNT, ShaderStage, stage_parts};

    #[test]
    fn gles3_struct_layouts_match_std140_and_vertex_strides() {
        assert_eq!(size_of::<Vertex>(), VERTEX_STRIDE);
        assert_eq!(size_of::<GpuInstance>(), INSTANCE_STRIDE);
        assert_eq!(size_of::<GrassInstance>(), INSTANCE_STRIDE);
        assert_eq!(size_of::<HudQuad>(), HUD_QUAD_STRIDE);
        assert_eq!(size_of::<FrameUniforms>(), UNIFORMS_BYTES);
        assert_eq!(size_of::<PointLight>() * 32, LIGHTS_BYTES);
        assert_eq!(SHADOW_SIZE_HIGH, 2048);
        assert_eq!(SHADOW_SIZE_PERF, 1024);
    }

    #[test]
    fn gles3_uses_shared_glsl_es3_and_tbdr_invalidation() {
        assert_eq!(SHADER_STAGE_COUNT, 16);
        assert!(stage_parts(ShaderStage::FsOpaque).len() <= 8);
        assert!(stage_parts(ShaderStage::FsGrass).len() <= 8);

        // Verify TBDR glInvalidateFramebuffer FFI symbol is declared and invoked
        let src = include_str!("gles3.rs");
        assert!(src.contains("pub fn glInvalidateFramebuffer("));
        assert!(src.contains("gl::glInvalidateFramebuffer("));
    }
}
