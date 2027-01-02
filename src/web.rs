//! Zero-copy C-ABI WebAssembly entrypoint for the static WebGL2 + Web Audio browser frontend.
//!
//! Zero external WASM/JS crates: exposes flat `#[unsafe(no_mangle)] pub extern "C" fn`
//! symbols reading and writing directly through WASM linear memory (`Float32Array`,
//! `Uint32Array`, `Uint8Array`). See `web/wasm/ABI.md` for the full specification.

#![cfg(target_arch = "wasm32")]

use core::alloc::Layout;
use core::mem::size_of;
use core::ptr;
use std::sync::Mutex;

use crate::audio::AudioEngine;
use crate::math::{Vec2, clamp};
use crate::net::protocol::encode_ascii_fixed;
use crate::observability::{FrameMetrics, MapOverrides, Telemetry};
use crate::platform::HapticsEngine;
use crate::platform::gamepad::GamepadSnapshot;
use crate::procgen;
use crate::procgen::grass::{GRASS_MESH_COUNT, build_grass_meshes};
use crate::render::font::{ATLAS_HEIGHT, ATLAS_WIDTH, build_font_atlas};
use crate::render::frame_pack::{
    DrawBatch, FramePacker, FrameUniforms, GpuInstance, MAX_POINT_LIGHTS, build_frame_uniforms,
    pack_point_lights,
};
use crate::render::glsl_es3::{SHADER_STAGE_COUNT, assemble_all_stages};
use crate::render::grass::{GrassField, GrassInstance};
use crate::render::textures::{TEX_DIM, bake_procedural_textures};
use crate::sim::Simulation;
use crate::types::{AltitudeRegime, GamePhase, InputState, Key, MeshData, MeshId, PointLight};

const FIXED_DT: f32 = 1.0 / 60.0;
const MAX_FIXED_STEPS_PER_FRAME: u32 = 6;
const TOTAL_MESH_COUNT: usize = MeshId::COUNT + GRASS_MESH_COUNT; // 44 + 4 = 48
const ALLOC_ALIGN: usize = 8;

const PRECISE_SCROLL_SCALE: f32 = 0.08;
const WHEEL_SCROLL_SCALE: f32 = 1.0;
const MAX_SCROLL_EVENT_DELTA: f32 = 8.0;
const MAX_MOUSE_EVENT_DELTA: f32 = 120.0;

/// Bitmask flags returned by `of_frame(dt_sec)`.
pub const FLAG_MAP_MESHES_DIRTY: u32 = 1 << 0;
pub const FLAG_CURSOR_LOCKED: u32 = 1 << 1;
pub const FLAG_IN_LOBBY_TEXT_INPUT: u32 = 1 << 2;
pub const FLAG_CONTROLS_DIRTY: u32 = 1 << 3;
pub const FLAG_CAMPAIGN_DIRTY: u32 = 1 << 4;

/// Pass indices for `of_instances_*` and `of_batch_*`.
pub const PASS_SHADOW: u32 = 0;
pub const PASS_OPAQUE: u32 = 1;
pub const PASS_ADDITIVE: u32 = 2;
pub const PASS_GRASS: u32 = 3;
pub const PASS_TRANSPARENT: u32 = 4;

struct WebTextures {
    noise: Vec<u8>,
    detail: Vec<u8>,
    ground: Vec<u8>,
    font: Vec<u8>,
}

struct WebShaders {
    buf: Vec<u8>,
    ranges: [(usize, usize); SHADER_STAGE_COUNT],
}

/// Stateful zero-allocation linear stereo resampler converting native `44100 Hz` synth PCM
/// to any browser `AudioContext.sampleRate` (`44100`, `48000`, `96000`, etc.).
struct AudioResampler {
    out_rate_hz: u32,
    phase: f64,
    prev_l: f32,
    prev_r: f32,
    curr_l: f32,
    curr_r: f32,
    primed: bool,
    src_buf: Vec<f32>,
}

impl AudioResampler {
    fn new() -> Self {
        Self {
            out_rate_hz: AudioEngine::sample_rate() as u32,
            phase: 0.0,
            prev_l: 0.0,
            prev_r: 0.0,
            curr_l: 0.0,
            curr_r: 0.0,
            primed: false,
            src_buf: Vec::with_capacity(2048),
        }
    }

    fn set_rate(&mut self, rate_hz: u32) {
        let clamped = rate_hz.clamp(8_000, 192_000);
        if clamped != self.out_rate_hz {
            self.out_rate_hz = clamped;
            self.phase = 0.0;
            self.primed = false;
        }
    }

    fn render(&mut self, audio: &mut AudioEngine, out: &mut [f32]) {
        let native = AudioEngine::sample_rate() as u32;
        if self.out_rate_hz == native {
            audio.render_stereo_pcm(out);
            return;
        }
        let out_frames = out.len() / 2;
        if out_frames == 0 {
            return;
        }
        let step = (native as f64) / (self.out_rate_hz as f64);
        let needed_src = ((out_frames as f64) * step).ceil() as usize + 4;
        if self.src_buf.len() < needed_src * 2 {
            self.src_buf.resize(needed_src * 2, 0.0);
        }

        if !self.primed {
            let mut init_pair = [0.0f32; 4];
            audio.render_stereo_pcm(&mut init_pair);
            self.prev_l = init_pair[0];
            self.prev_r = init_pair[1];
            self.curr_l = init_pair[2];
            self.curr_r = init_pair[3];
            self.phase = 0.0;
            self.primed = true;
        }

        let mut phase = self.phase;
        let mut src_steps_needed = 0usize;
        {
            let mut p = phase;
            for _ in 0..out_frames {
                p += step;
                let adv = p.floor() as usize;
                src_steps_needed += adv;
                p -= adv as f64;
            }
        }
        if self.src_buf.len() < src_steps_needed * 2 {
            self.src_buf.resize(src_steps_needed * 2, 0.0);
        }
        if src_steps_needed > 0 {
            audio.render_stereo_pcm(&mut self.src_buf[..src_steps_needed * 2]);
        }

        let mut src_idx = 0usize;
        let mut prev_l = self.prev_l;
        let mut prev_r = self.prev_r;
        let mut curr_l = self.curr_l;
        let mut curr_r = self.curr_r;

        for frame in 0..out_frames {
            let t = phase as f32;
            out[frame * 2] = prev_l + (curr_l - prev_l) * t;
            out[frame * 2 + 1] = prev_r + (curr_r - prev_r) * t;

            phase += step;
            while phase >= 1.0 {
                phase -= 1.0;
                prev_l = curr_l;
                prev_r = curr_r;
                if src_idx < src_steps_needed {
                    curr_l = self.src_buf[src_idx * 2];
                    curr_r = self.src_buf[src_idx * 2 + 1];
                    src_idx += 1;
                }
            }
        }

        self.phase = phase;
        self.prev_l = prev_l;
        self.prev_r = prev_r;
        self.curr_l = curr_l;
        self.curr_r = curr_r;
    }
}

struct WebEngine {
    sim: Simulation,
    audio: AudioEngine,
    resampler: AudioResampler,
    haptics: HapticsEngine,
    telemetry: Telemetry,
    input: InputState,
    width: u32,
    height: u32,
    accumulator: f32,
    uploaded_map_rev: u32,

    // Mesh table: [0..44] = MeshId::ALL, [44..48] = grass meshes
    meshes: Vec<MeshData>,

    // Frame packing buffers (stable addresses between `of_frame` calls)
    grass_field: GrassField,
    packer: FramePacker,
    uniforms: FrameUniforms,
    lights: Vec<PointLight>,
    grass_instances: Vec<GrassInstance>,
    grass_batches: Vec<DrawBatch>,
}

static TEXTURES: Mutex<Option<Box<WebTextures>>> = Mutex::new(None);
static SHADERS: Mutex<Option<Box<WebShaders>>> = Mutex::new(None);
static ENGINE: Mutex<Option<Box<WebEngine>>> = Mutex::new(None);

#[inline]
fn lock_textures() -> std::sync::MutexGuard<'static, Option<Box<WebTextures>>> {
    TEXTURES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[inline]
fn lock_shaders() -> std::sync::MutexGuard<'static, Option<Box<WebShaders>>> {
    SHADERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[inline]
fn lock_engine() -> std::sync::MutexGuard<'static, Option<Box<WebEngine>>> {
    ENGINE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

const fn key_from_index(idx: u32) -> Option<Key> {
    match idx {
        0 => Some(Key::W),
        1 => Some(Key::A),
        2 => Some(Key::S),
        3 => Some(Key::D),
        4 => Some(Key::Q),
        5 => Some(Key::E),
        6 => Some(Key::R),
        7 => Some(Key::V),
        8 => Some(Key::C),
        9 => Some(Key::G),
        10 => Some(Key::Space),
        11 => Some(Key::Shift),
        12 => Some(Key::Ctrl),
        13 => Some(Key::Tab),
        14 => Some(Key::Enter),
        15 => Some(Key::Escape),
        16 => Some(Key::F3),
        17 => Some(Key::Num1),
        18 => Some(Key::Num2),
        19 => Some(Key::Num3),
        20 => Some(Key::Num4),
        21 => Some(Key::Left),
        22 => Some(Key::Right),
        23 => Some(Key::Up),
        24 => Some(Key::Down),
        25 => Some(Key::F),
        26 => Some(Key::I),
        27 => Some(Key::J),
        28 => Some(Key::K),
        29 => Some(Key::L),
        30 => Some(Key::Z),
        31 => Some(Key::Alt),
        32 => Some(Key::BracketLeft),
        33 => Some(Key::BracketRight),
        34 => Some(Key::T),
        35 => Some(Key::P),
        36 => Some(Key::N),
        37 => Some(Key::B),
        38 => Some(Key::M),
        39 => Some(Key::Num5),
        40 => Some(Key::Num6),
        41 => Some(Key::H),
        42 => Some(Key::X),
        _ => None,
    }
}

// ============================================================================
// Linear Memory Allocator (8-byte aligned for u8 / u32 / f32 / f64 buffers)
// ============================================================================

#[unsafe(no_mangle)]
pub extern "C" fn of_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return ptr::NonNull::<u8>::dangling().as_ptr();
    }
    let Ok(layout) = Layout::from_size_align(len, ALLOC_ALIGN) else {
        return ptr::null_mut();
    };
    unsafe { std::alloc::alloc(layout) }
}

/// # Safety
/// `ptr` must have been returned by `of_alloc(len)` with the exact same `len` and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn of_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, ALLOC_ALIGN) {
        unsafe { std::alloc::dealloc(ptr, layout) };
    }
}

// ============================================================================
// Lifecycle & Configuration
// ============================================================================

#[unsafe(no_mangle)]
pub extern "C" fn of_init(seed: u32, width: u32, height: u32) {
    let w = width.max(1);
    let h = height.max(1);
    let sim = Simulation::new_with_overrides(seed as u64, MapOverrides::default());

    let mut meshes = Vec::with_capacity(TOTAL_MESH_COUNT);
    for (_, data) in procgen::build_all_meshes(&sim.world.map) {
        meshes.push(data);
    }
    for grass_mesh in build_grass_meshes() {
        meshes.push(grass_mesh);
    }

    let mut packer = FramePacker::new();
    packer.set_mesh_bounds_from_slice(&meshes);

    let uploaded_map_rev = sim.map_generation_rev;
    let engine = Box::new(WebEngine {
        sim,
        audio: AudioEngine::new(true),
        resampler: AudioResampler::new(),
        haptics: HapticsEngine::new(true, false),
        telemetry: Telemetry::new_in_memory(15),
        input: InputState {
            window_width: w,
            window_height: h,
            ..InputState::default()
        },
        width: w,
        height: h,
        accumulator: 0.0,
        uploaded_map_rev,
        meshes,
        grass_field: GrassField::new(),
        packer,
        uniforms: FrameUniforms::default(),
        lights: Vec::with_capacity(MAX_POINT_LIGHTS),
        grass_instances: Vec::with_capacity(4096),
        grass_batches: Vec::with_capacity(GRASS_MESH_COUNT),
    });

    *lock_engine() = Some(engine);
}

/// Configures multiplayer callsign, optional room code, and optional immediate auto-join
/// (for URL query parameters such as `?room=XK42&name=PILOT`).
///
/// # Safety
/// If `room_len > 0`, `room_ptr` must point to `room_len` valid bytes.
/// If `name_len > 0`, `name_ptr` must point to `name_len` valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn of_configure_mp(
    room_ptr: *const u8,
    room_len: usize,
    name_ptr: *const u8,
    name_len: usize,
    auto_join: u32,
) {
    let room_str = if !room_ptr.is_null() && room_len > 0 {
        core::str::from_utf8(unsafe { core::slice::from_raw_parts(room_ptr, room_len) })
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    } else {
        None
    };
    let name_str = if !name_ptr.is_null() && name_len > 0 {
        core::str::from_utf8(unsafe { core::slice::from_raw_parts(name_ptr, name_len) })
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return;
    };
    let server_url = eng.sim.mp.server_url.clone();
    eng.sim.mp.configure(&server_url, name_str, false);

    if auto_join != 0 {
        let target_room = room_str.unwrap_or("QUICK");
        eng.sim.start_multiplayer_room(target_room);
    } else if let Some(code) = room_str {
        let enc = encode_ascii_fixed::<6>(code);
        let len = enc.iter().take_while(|&&b| b != 0).count() as u8;
        eng.sim.mp.lobby.code_input = enc;
        eng.sim.mp.lobby.code_len = len;
    }
}

/// Optional multiplayer server URL override (e.g. `?server=ws://127.0.0.1:8080`).
///
/// # Safety
/// If `url_len > 0`, `url_ptr` must point to `url_len` valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn of_set_server_url(url_ptr: *const u8, url_len: usize) {
    if url_ptr.is_null() || url_len == 0 {
        return;
    }
    let Ok(url) = core::str::from_utf8(unsafe { core::slice::from_raw_parts(url_ptr, url_len) })
    else {
        return;
    };
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        let name = crate::net::protocol::decode_ascii_str(&eng.sim.mp.callsign);
        let mp_no_bots = eng.sim.mp.mp_no_bots;
        eng.sim.mp.configure(trimmed, Some(&name), mp_no_bots);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn of_resize(width: u32, height: u32) {
    let w = width.max(1);
    let h = height.max(1);
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.width = w;
        eng.height = h;
        eng.input.window_width = w;
        eng.input.window_height = h;
    }
}

// ============================================================================
// Input Forwarding
// ============================================================================

#[unsafe(no_mangle)]
pub extern "C" fn of_key(key_idx: u32, down: u32) {
    let Some(key) = key_from_index(key_idx) else {
        return;
    };
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.set_key(key, down != 0);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn of_text_char(byte: u8) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.push_typed_ascii(byte);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn of_backspace() {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.backspace_pressed = true;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn of_mouse_move(x: f32, y: f32, dx: f32, dy: f32) {
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return;
    };
    let w = eng.width as f32;
    let h = eng.height as f32;
    if x.is_finite() && y.is_finite() {
        eng.input.mouse_pos = Vec2::new(clamp(x, 0.0, w), clamp(y, 0.0, h));
    }
    let dragging = eng.input.mouse_left_down || eng.input.mouse_right_down;
    if eng.input.cursor_locked || dragging {
        let fx = if dx.is_finite() {
            clamp(dx, -MAX_MOUSE_EVENT_DELTA, MAX_MOUSE_EVENT_DELTA)
        } else {
            0.0
        };
        let fy = if dy.is_finite() {
            clamp(dy, -MAX_MOUSE_EVENT_DELTA, MAX_MOUSE_EVENT_DELTA)
        } else {
            0.0
        };
        eng.input.mouse_delta.x += fx;
        eng.input.mouse_delta.y += fy;
        if fx * fx + fy * fy > 4.0 {
            eng.input.using_gamepad = false;
        }
    }
}

/// Mouse button state matching DOM `MouseEvent.button` (`0 = left`, `1 = middle`, `2 = right`).
#[unsafe(no_mangle)]
pub extern "C" fn of_mouse_button(btn: u32, down: u32) {
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return;
    };
    match btn {
        0 => eng.input.set_mouse_left(down != 0),
        1 => eng.input.set_mouse_middle(down != 0),
        2 => eng.input.set_mouse_right(down != 0),
        _ => {}
    }
}

/// Serializes active `ControlBindings` into `out_ptr` (up to `cap` bytes) as pure ASCII.
/// Returns the byte length written (or required length if `out_ptr` is null / `cap == 0`).
///
/// # Safety
/// If `cap > 0` and `!out_ptr.is_null()`, `out_ptr` must be valid for `cap` byte writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn of_controls_export(out_ptr: *mut u8, cap: usize) -> usize {
    let guard = lock_engine();
    let Some(eng) = guard.as_deref() else {
        return 0;
    };
    let mut buf = [0u8; 512];
    let len = crate::controls::serialize_bindings_into(&eng.sim.controls, &mut buf);
    if out_ptr.is_null() || cap == 0 {
        return len;
    }
    let copy_len = len.min(cap);
    unsafe {
        ptr::copy_nonoverlapping(buf.as_ptr(), out_ptr, copy_len);
    }
    copy_len
}

/// Imports a serialized ASCII `ControlBindings` config string (e.g. from `localStorage`).
///
/// # Safety
/// If `len > 0`, `ptr` must point to `len` valid readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn of_controls_import(ptr: *const u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let bytes = unsafe { core::slice::from_raw_parts(ptr, len) };
    let Ok(text) = core::str::from_utf8(bytes) else {
        return;
    };
    let parsed = crate::controls::parse_bindings(text);
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.sim.set_controls(parsed);
    }
}

/// Serializes active or saved Galactic Campaign state into `out_ptr` (up to `cap` bytes) as pure
/// ASCII `V1` payload. Returns the byte length written (or required length if `out_ptr` is null
/// or `cap == 0`, or `0` when no campaign exists).
///
/// # Safety
/// If `cap > 0` and `!out_ptr.is_null()`, `out_ptr` must be valid for `cap` byte writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn of_campaign_export(out_ptr: *mut u8, cap: usize) -> usize {
    let guard = lock_engine();
    let Some(eng) = guard.as_deref() else {
        return 0;
    };
    let Some(state) = eng.sim.campaign_for_save() else {
        return 0;
    };
    let mut buf = [0u8; crate::campaign::CAMPAIGN_SAVE_BUF_SIZE];
    let len = crate::campaign::serialize_campaign_into(state, &mut buf);
    if out_ptr.is_null() || cap == 0 {
        return len;
    }
    let copy_len = len.min(cap);
    unsafe {
        ptr::copy_nonoverlapping(buf.as_ptr(), out_ptr, copy_len);
    }
    copy_len
}

/// Imports a serialized ASCII `V1` Galactic Campaign save string (e.g. from `localStorage`).
/// Returns `1` on valid parse & load, or `0` on invalid/corrupt payload.
///
/// # Safety
/// If `len > 0`, `ptr` must point to `len` valid readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn of_campaign_import(ptr: *const u8, len: usize) -> u32 {
    if ptr.is_null() || len == 0 {
        return 0;
    }
    let bytes = unsafe { core::slice::from_raw_parts(ptr, len) };
    let Ok(text) = core::str::from_utf8(bytes) else {
        return 0;
    };
    let Some(parsed) = crate::campaign::parse_campaign(text) else {
        return 0;
    };
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.sim.load_saved_campaign(parsed);
        return 1;
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn of_wheel(dy: f32, precise: u32) {
    if !dy.is_finite() {
        return;
    }
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return;
    };
    let is_precise = precise != 0;
    if is_precise {
        eng.input.has_precise_scroll = true;
    }
    let scale = if is_precise {
        PRECISE_SCROLL_SCALE
    } else {
        WHEEL_SCROLL_SCALE
    };
    let s = clamp(dy * scale, -MAX_SCROLL_EVENT_DELTA, MAX_SCROLL_EVENT_DELTA);
    eng.input.scroll_delta += s;
    if s.abs() > 0.05 {
        eng.input.using_gamepad = false;
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn of_gamepad(
    connected: u32,
    lx: f32,
    ly: f32,
    rx: f32,
    ry: f32,
    lt: f32,
    rt: f32,
    buttons_mask: u32,
) {
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return;
    };
    let bit = |n: u32| (buttons_mask & (1u32 << n)) != 0;
    let snap = GamepadSnapshot {
        connected: connected != 0,
        lx,
        ly,
        rx,
        ry,
        lt,
        rt,
        a: bit(0),
        b: bit(1),
        x: bit(2),
        y: bit(3),
        lb: bit(4),
        rb: bit(5),
        l3: bit(6),
        r3: bit(7),
        dpad_up: bit(8),
        dpad_down: bit(9),
        dpad_left: bit(10),
        dpad_right: bit(11),
        menu: bit(12),
        view: bit(13),
    };
    eng.input.apply_gamepad_snapshot(&snap);
}

#[unsafe(no_mangle)]
pub extern "C" fn of_touch_move(active: u32, strafe: f32, forward: f32) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.set_touch_move(active != 0, strafe, forward);
    }
}

/// Explicitly toggles mobile touch input mode (`1` = touch active, `0` = desktop M+KB active).
#[unsafe(no_mangle)]
pub extern "C" fn of_touch_mode(active: u32) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.set_touch_mode(active != 0);
        eng.sim.using_touch = eng.input.using_touch;
    }
}

/// Sets physical hardware keyboard presence/activity (`1` = hardware keyboard present/active,
/// `0` = mobile touch-only device with no physical keyboard; PRD 064).
#[unsafe(no_mangle)]
pub extern "C" fn of_set_hardware_keyboard(connected: u32) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.set_hardware_keyboard(connected != 0);
        eng.sim.has_hardware_keyboard = eng.input.has_hardware_keyboard;
        eng.sim.using_touch = eng.input.using_touch;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn of_set_cursor_locked(locked: u32) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.cursor_locked = locked != 0;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn of_clear_inputs() {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.input.clear_held_inputs();
        eng.input.cursor_locked = false;
    }
}

// ============================================================================
// Fixed-Step Simulation & Frame Buffer Packing
// ============================================================================

/// Steps the 60 Hz simulation, updates outdoor grass chunks, and packs `FrameUniforms`
/// (with OpenGL/WebGL2 `[-1, +1]` clip-space Z), point lights, per-pass draw batches,
/// and 2D HUD quads into zero-copy WASM linear memory buffers.
///
/// Returns bitmask flags:
/// - `bit 0 (1)`: `map_meshes_dirty` (call `of_rebuild_map_meshes()` and re-upload meshes `0` & `23`)
/// - `bit 1 (2)`: `cursor_locked` (`GamePhase::Playing`)
/// - `bit 2 (4)`: `in_lobby_text_input` (`GamePhase::Lobby && code_focused`)
#[unsafe(no_mangle)]
pub extern "C" fn of_frame(dt_sec: f32) -> u32 {
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return 0;
    };

    let raw_dt = if dt_sec.is_finite() && dt_sec > 0.0 {
        dt_sec.min(0.1)
    } else {
        0.0
    };
    eng.accumulator += raw_dt;

    let mut steps = 0u32;
    while eng.accumulator >= FIXED_DT && steps < MAX_FIXED_STEPS_PER_FRAME {
        let (cues, engine_state) = eng.sim.step(FIXED_DT, &eng.input);
        eng.audio.push_cues(&cues);
        eng.audio.update_engine(&engine_state);
        eng.haptics.set_enabled(eng.sim.haptics_enabled);
        eng.haptics.queue_pending(eng.sim.take_haptics());
        eng.input.begin_frame();
        eng.accumulator -= FIXED_DT;
        steps += 1;
    }
    if steps == MAX_FIXED_STEPS_PER_FRAME && eng.accumulator > FIXED_DT {
        eng.accumulator = 0.0;
    }
    eng.haptics.set_enabled(eng.sim.haptics_enabled);
    let _ = eng.haptics.flush_rumble(raw_dt);

    let aspect = (eng.width as f32) / (eng.height as f32).max(1.0);
    let snap_telemetry = eng.telemetry.snapshot();
    let snapshot = eng.sim.build_snapshot(&snap_telemetry, aspect);

    let in_campaign = snapshot.hud.game_phase == GamePhase::Campaign;
    if !in_campaign {
        eng.grass_field.update(
            &eng.sim.world,
            snapshot.camera_eye,
            snapshot.camera_altitude,
        );
    }

    // Pack uniforms using OpenGL / WebGL2 `[-1, +1]` clip-space Z convention.
    let (mut uniforms, basis, _) = build_frame_uniforms(&snapshot, eng.width, eng.height, true);
    pack_point_lights(&snapshot.lights, &basis, &mut uniforms, &mut eng.lights);
    eng.uniforms = uniforms;

    let mut total_instances =
        eng.packer
            .prepare_instance_batches(&snapshot, &basis, basis.shadow_fade > 0.01);
    if !in_campaign {
        total_instances += eng
            .packer
            .collect_grass(&eng.grass_field, &snapshot, &basis);
        eng.packer.pack_grass_contiguous(
            &eng.grass_field,
            &mut eng.grass_instances,
            &mut eng.grass_batches,
        );
    } else {
        eng.grass_instances.clear();
        eng.grass_batches.clear();
    }
    eng.packer.pack_hud(&snapshot, eng.width, eng.height);

    let draw_calls = (eng.packer.shadow_batches.len()
        + eng.packer.opaque_batches.len()
        + eng.packer.transparent_batches.len()
        + eng.packer.additive_batches.len()
        + eng.grass_batches.len()
        + 8) as u32;
    let frame_ms = if raw_dt > 0.0 {
        raw_dt * 1000.0
    } else {
        16.667
    };
    eng.telemetry.record_frame(
        eng.sim.time,
        FrameMetrics {
            frame_ms,
            sim_ms: 0.0,
            render_ms: 0.0,
            draw_calls,
            instances: total_instances,
            altitude_m: snapshot.camera_altitude,
            regime: AltitudeRegime::from_altitude(snapshot.camera_altitude),
            player_pos: snapshot.camera_eye,
        },
    );

    let mut flags = 0u32;
    if eng.sim.map_generation_rev != eng.uploaded_map_rev {
        flags |= FLAG_MAP_MESHES_DIRTY;
    }
    if snapshot.hud.game_phase == GamePhase::Playing {
        flags |= FLAG_CURSOR_LOCKED;
    }
    if snapshot.hud.game_phase == GamePhase::Lobby && eng.sim.mp.lobby.code_focused {
        flags |= FLAG_IN_LOBBY_TEXT_INPUT;
    }
    if eng.sim.take_controls_dirty() {
        flags |= FLAG_CONTROLS_DIRTY;
    }
    if eng.sim.campaign.take_dirty() {
        flags |= FLAG_CAMPAIGN_DIRTY;
    }
    flags
}

// ============================================================================
// Procedural PBR & Font Texture Accessors
// ============================================================================

#[unsafe(no_mangle)]
pub extern "C" fn of_bake_textures() {
    let mut guard = lock_textures();
    if guard.is_some() {
        return;
    }
    let baked = bake_procedural_textures();
    let font = build_font_atlas();
    *guard = Some(Box::new(WebTextures {
        noise: baked.noise,
        detail: baked.detail,
        ground: baked.ground,
        font,
    }));
}

/// Optional cleanup helper to free CPU-side baked texture copies and assembled GLSL ES 3.00
/// shader staging buffers once uploaded/compiled by WebGL2.
#[unsafe(no_mangle)]
pub extern "C" fn of_release_textures() {
    *lock_textures() = None;
    *lock_shaders() = None;
}

// ============================================================================
// Shared GLSL ES 3.00 Shader Source Accessors (Single Source with Android GLES3)
// ============================================================================

fn ensure_shaders_built(slot: &mut Option<Box<WebShaders>>) -> &WebShaders {
    slot.get_or_insert_with(|| {
        let (buf, ranges) = assemble_all_stages();
        Box::new(WebShaders { buf, ranges })
    })
}

/// Returns total number of canonical GLSL ES 3.00 shader stages (`16`).
#[unsafe(no_mangle)]
pub extern "C" fn of_shader_count() -> u32 {
    SHADER_STAGE_COUNT as u32
}

/// Returns UTF-8 pointer to assembled GLSL ES 3.00 shader stage `id` (`0..16`), lazily building
/// the contiguous staging buffer (freed in [`of_release_textures`]).
#[unsafe(no_mangle)]
pub extern "C" fn of_shader_src_ptr(id: u32) -> *const u8 {
    let idx = id as usize;
    if idx >= SHADER_STAGE_COUNT {
        return ptr::null();
    }
    let mut guard = lock_shaders();
    let shaders = ensure_shaders_built(&mut guard);
    let (off, _) = shaders.ranges[idx];
    unsafe { shaders.buf.as_ptr().add(off) }
}

/// Returns UTF-8 byte length of assembled GLSL ES 3.00 shader stage `id` (`0..16`).
#[unsafe(no_mangle)]
pub extern "C" fn of_shader_src_len(id: u32) -> u32 {
    let idx = id as usize;
    if idx >= SHADER_STAGE_COUNT {
        return 0;
    }
    let mut guard = lock_shaders();
    let shaders = ensure_shaders_built(&mut guard);
    shaders.ranges[idx].1 as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn of_tex_dim() -> u32 {
    TEX_DIM as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn of_noise_tex_ptr() -> *const u8 {
    lock_textures()
        .as_deref()
        .map_or(ptr::null(), |t| t.noise.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn of_detail_tex_ptr() -> *const u8 {
    lock_textures()
        .as_deref()
        .map_or(ptr::null(), |t| t.detail.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn of_ground_tex_ptr() -> *const u8 {
    lock_textures()
        .as_deref()
        .map_or(ptr::null(), |t| t.ground.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn of_font_tex_ptr() -> *const u8 {
    lock_textures()
        .as_deref()
        .map_or(ptr::null(), |t| t.font.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn of_font_tex_width() -> u32 {
    ATLAS_WIDTH
}

#[unsafe(no_mangle)]
pub extern "C" fn of_font_tex_height() -> u32 {
    ATLAS_HEIGHT
}

// ============================================================================
// Procedural 3D Mesh Accessors (`0..44` scene MeshId + `44..48` grass meshes)
// ============================================================================

#[unsafe(no_mangle)]
pub extern "C" fn of_mesh_count() -> u32 {
    TOTAL_MESH_COUNT as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn of_rebuild_map_meshes() {
    let mut guard = lock_engine();
    let Some(eng) = guard.as_deref_mut() else {
        return;
    };
    let map_meshes = procgen::build_map_meshes(&eng.sim.world.map);
    for (id, data) in map_meshes {
        let idx = id.index();
        if idx < eng.meshes.len() {
            eng.packer.set_mesh_bounds(id, &data);
            eng.meshes[idx] = data;
        }
    }
    eng.uploaded_map_rev = eng.sim.map_generation_rev;
}

#[unsafe(no_mangle)]
pub extern "C" fn of_mesh_verts_ptr(id: u32) -> *const f32 {
    lock_engine()
        .as_deref()
        .and_then(|e| e.meshes.get(id as usize))
        .map_or(ptr::null(), |m| m.vertices.as_ptr().cast::<f32>())
}

/// Returns the number of `f32` scalars in mesh `id`'s vertex buffer
/// (`vertex_count * 12`, where each `Vertex` is `12` `f32`s = `48` bytes:
/// `pos[3], normal[3], uv[2], color[4]`).
#[unsafe(no_mangle)]
pub extern "C" fn of_mesh_verts_len(id: u32) -> u32 {
    lock_engine()
        .as_deref()
        .and_then(|e| e.meshes.get(id as usize))
        .map_or(0, |m| (m.vertices.len() * 12) as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn of_mesh_indices_ptr(id: u32) -> *const u32 {
    lock_engine()
        .as_deref()
        .and_then(|e| e.meshes.get(id as usize))
        .map_or(ptr::null(), |m| m.indices.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn of_mesh_indices_len(id: u32) -> u32 {
    lock_engine()
        .as_deref()
        .and_then(|e| e.meshes.get(id as usize))
        .map_or(0, |m| m.indices.len() as u32)
}

// ============================================================================
// Frame Uniforms, Point Lights, HUD Quads, and Per-Pass Draw Batches
// ============================================================================

#[unsafe(no_mangle)]
pub extern "C" fn of_uniforms_ptr() -> *const f32 {
    lock_engine()
        .as_deref()
        .map_or(ptr::null(), |e| (&raw const e.uniforms).cast::<f32>())
}

#[unsafe(no_mangle)]
pub extern "C" fn of_uniforms_f32_len() -> u32 {
    (size_of::<FrameUniforms>() / size_of::<f32>()) as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn of_lights_ptr() -> *const f32 {
    lock_engine()
        .as_deref()
        .map_or(ptr::null(), |e| e.lights.as_ptr().cast::<f32>())
}

#[unsafe(no_mangle)]
pub extern "C" fn of_lights_count() -> u32 {
    lock_engine()
        .as_deref()
        .map_or(0, |e| e.lights.len() as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn of_hud_quads_ptr() -> *const f32 {
    lock_engine()
        .as_deref()
        .map_or(ptr::null(), |e| e.packer.hud_quads.as_ptr().cast::<f32>())
}

#[unsafe(no_mangle)]
pub extern "C" fn of_hud_quads_count() -> u32 {
    lock_engine()
        .as_deref()
        .map_or(0, |e| e.packer.hud_quads.len() as u32)
}

fn pass_batches(eng: &WebEngine, pass: u32) -> (&[DrawBatch], usize) {
    match pass {
        PASS_SHADOW => (&eng.packer.shadow_batches, eng.packer.shadow_range.0),
        PASS_OPAQUE => (&eng.packer.opaque_batches, eng.packer.opaque_range.0),
        PASS_ADDITIVE => (&eng.packer.additive_batches, eng.packer.additive_range.0),
        PASS_GRASS => (&eng.grass_batches, 0),
        PASS_TRANSPARENT => (
            &eng.packer.transparent_batches,
            eng.packer.transparent_range.0,
        ),
        _ => (&[], 0),
    }
}

/// Returns pointer to the contiguous `GpuInstance` array (`24` `f32`s = `96` bytes each)
/// for `pass` (`0=shadow`, `1=opaque`, `2=additive`, `3=grass`, `4=transparent`).
#[unsafe(no_mangle)]
pub extern "C" fn of_instances_ptr(pass: u32) -> *const f32 {
    let guard = lock_engine();
    let Some(eng) = guard.as_deref() else {
        return ptr::null();
    };
    match pass {
        PASS_GRASS => eng.grass_instances.as_ptr().cast::<f32>(),
        PASS_SHADOW | PASS_OPAQUE | PASS_ADDITIVE | PASS_TRANSPARENT => {
            let (start, count) = match pass {
                PASS_SHADOW => eng.packer.shadow_range,
                PASS_OPAQUE => eng.packer.opaque_range,
                PASS_ADDITIVE => eng.packer.additive_range,
                PASS_TRANSPARENT => eng.packer.transparent_range,
                _ => (0, 0),
            };
            if count == 0 {
                eng.packer.staged_instances.as_ptr().cast::<f32>()
            } else {
                unsafe { eng.packer.staged_instances.as_ptr().add(start) }.cast::<f32>()
            }
        }
        _ => ptr::null(),
    }
}

/// Returns the number of `GpuInstance` elements (`24` `f32`s = `96` bytes each) in `pass`.
#[unsafe(no_mangle)]
pub extern "C" fn of_instances_count(pass: u32) -> u32 {
    let guard = lock_engine();
    let Some(eng) = guard.as_deref() else {
        return 0;
    };
    match pass {
        PASS_SHADOW => eng.packer.shadow_range.1 as u32,
        PASS_OPAQUE => eng.packer.opaque_range.1 as u32,
        PASS_ADDITIVE => eng.packer.additive_range.1 as u32,
        PASS_GRASS => eng.grass_instances.len() as u32,
        PASS_TRANSPARENT => eng.packer.transparent_range.1 as u32,
        _ => 0,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn of_batch_count(pass: u32) -> u32 {
    lock_engine()
        .as_deref()
        .map_or(0, |e| pass_batches(e, pass).0.len() as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn of_batch_mesh_id(pass: u32, idx: u32) -> u32 {
    lock_engine()
        .as_deref()
        .and_then(|e| pass_batches(e, pass).0.get(idx as usize))
        .map_or(0, |b| b.mesh_idx as u32)
}

/// Returns the 0-based instance offset inside `of_instances_ptr(pass)` for batch `idx`.
#[unsafe(no_mangle)]
pub extern "C" fn of_batch_first(pass: u32, idx: u32) -> u32 {
    lock_engine()
        .as_deref()
        .and_then(|e| {
            let (batches, base) = pass_batches(e, pass);
            batches
                .get(idx as usize)
                .map(|b| b.start.saturating_sub(base) as u32)
        })
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn of_batch_count_inst(pass: u32, idx: u32) -> u32 {
    lock_engine()
        .as_deref()
        .and_then(|e| pass_batches(e, pass).0.get(idx as usize))
        .map_or(0, |b| b.count as u32)
}

// ============================================================================
// Procedural Stereo Web Audio PCM Output
// ============================================================================

#[unsafe(no_mangle)]
pub extern "C" fn of_audio_sample_rate() -> u32 {
    AudioEngine::sample_rate() as u32
}

/// Configures output PCM sample rate (e.g. `44100` or `48000` Hz from `AudioContext.sampleRate`).
#[unsafe(no_mangle)]
pub extern "C" fn of_audio_set_sample_rate(rate_hz: u32) {
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.resampler.set_rate(rate_hz);
    }
}

/// Renders `frames` interleaved stereo `f32` PCM samples (`frames * 2` floats) into `out_ptr`.
///
/// # Safety
/// If `frames > 0`, `out_ptr` must be 4-byte aligned and valid for `frames * 2` `f32` writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn of_audio_render(out_ptr: *mut f32, frames: u32) {
    if out_ptr.is_null() || frames == 0 {
        return;
    }
    let samples = (frames as usize) * 2;
    let out = unsafe { core::slice::from_raw_parts_mut(out_ptr, samples) };
    let mut guard = lock_engine();
    if let Some(eng) = guard.as_deref_mut() {
        eng.resampler.render(&mut eng.audio, out);
    } else {
        out.fill(0.0);
    }
}

// ============================================================================
// Controller & Web Haptics Output
// ============================================================================

/// Returns and clears the latest packed `u32` rumble descriptor produced by `of_frame`
/// (`0` = none). Bit layout:
/// - bits `0..=7`: `duration_ms` (`u8`)
/// - bits `8..=15`: `strong` (`0..=255` -> `strongMagnitude = u8 / 255.0`)
/// - bits `16..=23`: `weak` (`0..=255` -> `weakMagnitude = u8 / 255.0`)
/// - bits `24..=31`: `cue_id + 1` (`1..=11`, `0` reserved for none)
#[unsafe(no_mangle)]
pub extern "C" fn of_haptics_take() -> u32 {
    let mut guard = lock_engine();
    guard
        .as_deref_mut()
        .map_or(0, |eng| eng.haptics.take_rumble_packed())
}

const _: () = {
    assert!(size_of::<GpuInstance>() == 96);
    assert!(size_of::<GrassInstance>() == 96);
    assert!(size_of::<FrameUniforms>() == 416);
    assert!(size_of::<PointLight>() == 32);
};
