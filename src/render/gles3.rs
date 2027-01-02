//! Raw OpenGL ES 3.0 (`libGLESv3.so`) HDR PBR renderer for native Android (`aarch64-linux-android`).
//!
//! Zero external OpenGL crates: links directly against Android NDK `GLESv3` via raw C-ABI FFI.
//! Faithful 1:1 Rust port of the proven WebGL2 GLSL ES 3.00 pipeline (`web/webgl2.js`):
//! - `512x512` mipmapped procedural PBR textures (`noise_tex`, `detail_tex`, `ground_tex`) + `128x48` `R8` `font_tex`
//! - All `48` procedural meshes (`0..44` `MeshId` + `44..48` grass) with live `Terrain`/`PlanetSphere` hot-swap
//! - `FrameUniforms` (`416 B`, OpenGL `[-1, +1]` Z) and `PointLights` (`32 * 32 B`) `std140` UBOs
//! - 5-pass HDR pipeline: Shadow (`2048` HIGH / `1024` PERF `DEPTH_COMPONENT24` + 12-tap Vogel / 4-tap PCF),
//!   HDR Offscreen FBO (`RGBA16F` when `GL_EXT_color_buffer_float` available, graceful `RGBA8` fallback) with
//!   Sky Dome + 16-material Opaque PBR + Swaying Grass + Back-to-Front Transparent + Additive HDR Glow,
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
// GLSL ES 3.00 Shader Sources (1:1 Faithful Port of web/webgl2.js)
// ============================================================================

pub const GLSL_HEADER: &str =
    "#version 300 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2D;\n";

pub const GLSL_UNIFORMS_BLOCK: &str = r#"
layout(std140) uniform FrameUniforms {
  mat4 view_proj;
  mat4 shadow_vp;
  vec4 camera_pos;
  vec4 camera_fwd;
  vec4 camera_right;
  vec4 camera_up;
  vec4 sun_dir;
  vec4 sun_color;
  vec4 screen_params;
  vec4 fx_params;
  vec4 b_zen;
  vec4 b_hor;
  vec4 b_pol;
  vec4 b_ocn;
  vec4 w_params;
  vec4 wind_params;
  vec4 grass_pushers[4];
} u;
"#;

pub const GLSL_COMMON_HELPERS: &str = r#"
float saturate(float x) { return clamp(x, 0.0, 1.0); }
vec3 saturate3(vec3 x) { return clamp(x, vec3(0.0), vec3(1.0)); }
vec3 to_linear(vec3 c) { return pow(max(c, vec3(0.0)), vec3(2.2)); }

float hash21(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

float hash31(vec3 p) {
  p = fract(p * 0.1031);
  p += dot(p, p.zyx + 31.32);
  return fract((p.x + p.y) * p.z);
}

vec3 hash33(vec3 p) {
  p = fract(p * vec3(0.1031, 0.1030, 0.0973));
  p += dot(p, p.yxz + 33.33);
  return fract((p.xxy + p.yxx) * p.zyx);
}

float vnoise3(vec3 p) {
  vec3 i = floor(p);
  vec3 f = fract(p);
  vec3 u3 = f * f * (3.0 - 2.0 * f);
  float nx00 = mix(hash31(i + vec3(0.0, 0.0, 0.0)), hash31(i + vec3(1.0, 0.0, 0.0)), u3.x);
  float nx10 = mix(hash31(i + vec3(0.0, 1.0, 0.0)), hash31(i + vec3(1.0, 1.0, 0.0)), u3.x);
  float nx01 = mix(hash31(i + vec3(0.0, 0.0, 1.0)), hash31(i + vec3(1.0, 0.0, 1.0)), u3.x);
  float nx11 = mix(hash31(i + vec3(0.0, 1.0, 1.0)), hash31(i + vec3(1.0, 1.0, 1.0)), u3.x);
  return mix(mix(nx00, nx10, u3.y), mix(nx01, nx11, u3.y), u3.z);
}

vec2 box_uv(vec3 p, vec3 N) {
  vec3 a = abs(N);
  return (a.y > 0.5) ? p.xz : ((a.x > 0.5) ? p.yz : p.xy);
}

vec4 tri_samp(sampler2D tx, vec3 p, vec3 N, float s) {
  vec3 w = abs(N);
  w *= w;
  w *= w;
  w /= max(w.x + w.y + w.z, 1e-4);
  return texture(tx, p.yz * s) * w.x + texture(tx, p.xz * s) * w.y + texture(tx, p.xy * s) * w.z;
}

vec3 tri_norm(sampler2D dt, vec3 p, vec3 N, float s, float str) {
  vec3 w = abs(N);
  w *= w;
  w *= w;
  w /= max(w.x + w.y + w.z, 1e-4);
  vec2 tx = texture(dt, p.yz * s).rg * 2.0 - 1.0;
  vec2 ty = texture(dt, p.xz * s).rg * 2.0 - 1.0;
  vec2 tz = texture(dt, p.xy * s).rg * 2.0 - 1.0;
  return normalize(N + (vec3(0.0, tx.y, tx.x) * w.x + vec3(ty.x, 0.0, ty.y) * w.y + vec3(tz.x, tz.y, 0.0) * w.z) * str);
}

vec3 dom_norm(sampler2D dt, vec3 p, vec3 N, float s, float str) {
  vec3 a = abs(N);
  vec2 d = texture(dt, box_uv(p, N) * s).rg * 2.0 - 1.0;
  vec3 off = (a.y > 0.5) ? vec3(d.x, 0.0, d.y) : ((a.x > 0.5) ? vec3(0.0, d.y, d.x) : vec3(d.x, d.y, 0.0));
  return normalize(N + off * str);
}

float hblend(float m, float ha, float hb, float dp) {
  float ma = ha * 0.72 + (1.0 - m) * 1.28;
  float mb = hb * 0.72 + m * 1.28;
  float mx = max(ma, mb) - dp;
  float wa = max(ma - mx, 0.0);
  float wb = max(mb - mx, 0.0);
  return wb / max(wa + wb, 1e-4);
}

vec4 sample_ground_2scale(sampler2D gt, vec2 xz, float dist) {
  vec4 g0 = texture(gt, xz * 0.26);
  vec2 rxz = vec2(xz.x * 0.80 - xz.y * 0.60, xz.x * 0.60 + xz.y * 0.80);
  vec4 g1 = texture(gt, rxz * 0.068);
  vec2 n0 = g0.rg * 2.0 - 1.0;
  vec2 n1r = g1.rg * 2.0 - 1.0;
  vec2 n1 = vec2(n1r.x * 0.80 + n1r.y * 0.60, -n1r.x * 0.60 + n1r.y * 0.80);
  float df = smoothstep(12.0, 72.0, dist);
  float w = mix(0.28, 1.0, df);
  vec2 nb = mix(n0, n1, w);
  float hb = mix(g0.b, g1.b, w);
  float ab = mix(g0.a, g1.a, w);
  float mf = 1.0 - smoothstep(5.0, 24.0, dist);
  if (mf > 0.01) {
    vec4 gm = texture(gt, xz * 1.12);
    vec2 nm = gm.rg * 2.0 - 1.0;
    nb = mix(nb, nb * 0.62 + nm * 0.68, mf * 0.72);
    hb = mix(hb, hb * 0.65 + gm.b * 0.35, mf * 0.65);
    ab = mix(ab, ab * 0.58 + gm.a * 0.42, mf * 0.78);
  }
  return vec4(nb, hb, ab);
}

vec3 eval_star_layer(vec3 dir, float scale, float density, float time) {
  vec3 p = dir * scale;
  vec3 cell = floor(p);
  vec3 f = fract(p) - 0.5;
  vec3 rnd = hash33(cell);
  float exist = step(density, rnd.z);
  float d = length(f - (rnd - 0.5) * 0.68);
  float core = exp(-d * d * 88.0) * exist;
  float tw = 0.84 + 0.16 * sin(time * (2.5 + rnd.x * 5.0) + rnd.y * 40.0);
  float lum = pow(max(rnd.x, 0.0), 2.0) * 5.2 + 0.42;
  return mix(vec3(0.45, 0.74, 1.0), vec3(1.0, 0.76, 0.48), rnd.y) * (core * lum * tw);
}

vec3 compute_atmo_sky(vec3 rd, vec3 sd, vec3 sc, float alt, vec3 bz, vec3 bh) {
  float st = smoothstep(900.0, 2750.0, alt);
  float ht = smoothstep(200.0, 1600.0, alt);
  float hy = -0.02 - 0.14 * smoothstep(250.0, 3200.0, alt);
  float el = saturate((rd.y - hy) / max(1.0 - hy, 0.15));
  float sdot = max(dot(rd, sd), 0.0);
  float sh = pow(sdot, 3.0);
  vec3 zen = mix(bz, bz * 0.16, ht);
  vec3 warm_h = mix(bh * 1.32, sc * 0.78, 0.56);
  vec3 hor = mix(bh, warm_h, 0.18 + 0.72 * sh);
  vec3 sky = mix(hor, zen, pow(el, 0.44));
  if (rd.y < hy) {
    sky = mix(hor, mix(bh * 0.32, bz * 0.38, ht), saturate((hy - rd.y) * 5.5));
  }
  sky += sc * (pow(sdot, 10.0) * 0.28 + pow(sdot, 92.0) * 0.92) * (1.0 - 0.65 * st);
  float lb = exp(-pow((rd.y - hy) * 14.0, 2.0));
  float lv = smoothstep(600.0, 1800.0, alt) * (1.0 - smoothstep(2600.0, 3900.0, alt));
  return sky * (1.0 - st) + mix(vec3(0.08, 0.54, 1.40), bh * 2.2, 0.34) * lb * lv * (0.45 + 0.55 * sh);
}

vec3 weather_fog_col(int wk, vec3 bh) {
  if (wk == 1) return mix(bh, vec3(0.14, 0.19, 0.28), 0.74);
  if (wk == 2) return vec3(0.58, 0.66, 0.78);
  if (wk == 3) return vec3(0.56, 0.36, 0.18);
  if (wk == 4) return vec3(0.24, 0.12, 0.10);
  return bh;
}

vec3 apply_aerial_fog(vec3 col, vec3 wp, vec3 ce, float ca, float dist, vec3 Ls, vec3 sc) {
  float af = 1.0 - smoothstep(650.0, 1550.0, ca);
  if (af <= 0.005) return col;
  int wk = int(round(u.w_params.x));
  float wi = u.w_params.y;
  vec3 wcol = weather_fog_col(wk, u.b_hor.rgb);
  float fst = mix(145.0, 22.0, wi);
  float frt = 0.00034 * u.b_zen.w * (1.0 + wi * (wk == 3 ? 6.5 : (wk == 2 ? 5.2 : 2.8)));
  float ft = (1.0 - exp(-max(dist - fst, 0.0) * frt)) * af * mix(0.86, 0.94, wi);
  float sa = pow(max(dot(normalize(wp - ce), Ls), 0.0), 4.0);
  vec3 fc = mix(mix(u.b_hor.rgb, mix(u.b_hor.rgb, sc * 0.72, 0.55), 0.20 + 0.62 * sa), wcol, wi * 0.86);
  return mix(col, fc, ft);
}
"#;

pub const VS_SHADOW_BODY: &str = r#"
layout(location = 0) in vec3 a_pos;
layout(location = 4) in vec4 a_m0;
layout(location = 5) in vec4 a_m1;
layout(location = 6) in vec4 a_m2;
layout(location = 7) in vec4 a_m3;

void main() {
  mat4 model = mat4(a_m0, a_m1, a_m2, a_m3);
  gl_Position = u.shadow_vp * (model * vec4(a_pos, 1.0));
}
"#;

pub const FS_SHADOW_BODY: &str = "\nvoid main() {}\n";

pub const VS_FULLSCREEN_BODY: &str = r#"
layout(location = 0) in vec2 a_pos;
out vec2 v_uv;

void main() {
  v_uv = a_pos * 0.5 + 0.5;
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

pub const VS_SKY_BODY: &str = r#"
layout(location = 0) in vec2 a_pos;
out vec2 v_uv;

void main() {
  v_uv = a_pos * 0.5 + 0.5;
  gl_Position = vec4(a_pos, 1.0, 1.0);
}
"#;

pub const FS_SKY_BODY: &str = r#"
uniform sampler2D u_noise_tex;
uniform sampler2D u_detail_tex;

in vec2 v_uv;
out vec4 fragColor;

void main() {
  vec2 ndc = v_uv * 2.0 - 1.0;
  vec3 rd = normalize(u.camera_fwd.xyz + ndc.x * u.camera_right.w * u.camera_right.xyz + ndc.y * u.camera_up.w * u.camera_up.xyz);
  float alt = u.camera_pos.w;
  vec3 sd = normalize(u.sun_dir.xyz);
  vec3 sc = to_linear(u.sun_color.rgb);
  float t = u.sun_color.w;
  float st = smoothstep(900.0, 2750.0, alt);
  float sv = smoothstep(750.0, 2400.0, alt);
  vec3 col = compute_atmo_sky(rd, sd, sc, alt, u.b_zen.rgb, u.b_hor.rgb);
  int wk = int(round(u.w_params.x));
  float wi = u.w_params.y;
  float wl = u.w_params.z;
  float sdot = max(dot(rd, sd), 0.0);

  if (rd.y > 0.03 && st < 0.88) {
    vec2 cp = rd.xz / (rd.y + 0.18);
    float w1 = texture(u_noise_tex, cp * 0.18 + vec2(t * 0.0022, t * 0.0009)).r;
    float w2 = texture(u_detail_tex, cp * 0.38 - vec2(t * 0.0014, t * 0.0018)).a;
    float cm = smoothstep(0.45, 0.82, w1 * 0.66 + w2 * 0.40) * smoothstep(0.03, 0.22, rd.y) * (1.0 - st * 1.12) * (1.0 - wi * 0.65);
    vec3 ccol = mix(u.b_hor.rgb * 1.10 + vec3(0.08, 0.10, 0.14), sc * 1.15, 0.42 + 0.58 * pow(sdot, 2.0));
    col = mix(col, ccol, cm * 0.32);
  }

  vec3 sbg = vec3(0.0010, 0.0018, 0.0052);
  if (sv > 0.005) {
    float gd = dot(rd, normalize(vec3(0.32, 0.80, -0.50)));
    float band = exp(-gd * gd * 11.0);
    vec2 nuv = vec2(atan(rd.z, rd.x) * 0.159155, rd.y * 0.5 + 0.5);
    float nn = texture(u_noise_tex, nuv * vec2(2.6, 1.8) + vec2(0.1, 0.3)).r;
    float nd = texture(u_noise_tex, nuv * vec2(5.2, 3.6) - vec2(0.2, 0.1)).b;
    vec3 neb = mix(vec3(0.008, 0.024, 0.072), vec3(0.048, 0.018, 0.068), nd) * band * smoothstep(0.28, 0.82, nn) * 1.35;
    vec3 stars = eval_star_layer(rd, 130.0, 0.946, t)
               + eval_star_layer(rd, 245.0, 0.958, t) * 0.72
               + eval_star_layer(rd, 390.0, 0.968, t) * 0.45;
    col += (sbg + neb) * st + stars * (sv * mix(saturate(rd.y * 2.5 + 0.15), 1.0, st));
  } else {
    col += sbg * st;
  }

  col += sc * (smoothstep(0.9989, 0.9996, sdot) * 18.0 + pow(sdot, 320.0) * 2.6 + pow(sdot, 28.0) * 0.24 * st) * (1.0 - wi * 0.74);

  if (wi > 0.01) {
    vec3 wc = weather_fog_col(wk, u.b_hor.rgb);
    vec3 ov = mix(wc * 0.38, wc * 1.06, pow(max(1.0 - saturate(rd.y), 0.0), 1.6));
    col = mix(col, ov, wi * 0.68);
  }
  if (wl > 0.01) {
    vec3 lc = mix(vec3(0.68, 0.84, 1.20), vec3(1.20, 0.52, 0.22), step(3.5, u.w_params.x));
    col += lc * wl * (0.24 + 0.55 * saturate(rd.y + 0.15));
  }
  fragColor = vec4(col, 1.0);
}
"#;

pub const VS_SCENE_BODY: &str = r#"
uniform float u_perf_mode;

layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec3 a_norm;
layout(location = 2) in vec2 a_uv;
layout(location = 3) in vec4 a_col;
layout(location = 4) in vec4 a_m0;
layout(location = 5) in vec4 a_m1;
layout(location = 6) in vec4 a_m2;
layout(location = 7) in vec4 a_m3;
layout(location = 8) in vec4 a_inst_col;
layout(location = 9) in vec4 a_mat;

out vec3 v_world_pos;
out vec3 v_local_pos;
out vec3 v_world_normal;
out vec2 v_uv;
out vec4 v_vert_color;
out vec4 v_inst_color;
out vec4 v_material;
out vec4 v_shadow_pos;

mat3 cofactor3x3(mat4 m) {
  vec3 c0 = m[0].xyz, c1 = m[1].xyz, c2 = m[2].xyz;
  return mat3(cross(c1, c2), cross(c2, c0), cross(c0, c1));
}

void main() {
  mat4 model = mat4(a_m0, a_m1, a_m2, a_m3);
  vec3 lp = a_pos;
  vec3 ln = a_norm;
  bool is_g = (a_mat.w > 15.5 && a_mat.w < 16.5);
  float slod = 1.0;

  if (is_g) {
    vec3 base = model[3].xyz;
    float gd = length(base - u.camera_pos.xyz);
    float grass_scale = (u_perf_mode > 0.5) ? 0.55 : 1.0;
    float fade_start = 42.0 * grass_scale;
    float fade_end = max(u.wind_params.w * grass_scale, fade_start + 6.0);
    float keep = 1.0 - smoothstep(fade_start, fade_end, gd);
    float rk = a_mat.x * 0.84;
    slod = smoothstep(rk, rk + 0.16, keep);
    if (slod <= 0.002) {
      gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
      v_world_pos = base;
      v_local_pos = vec3(0.0);
      v_world_normal = vec3(0.0, 1.0, 0.0);
      v_uv = vec2(0.0);
      v_vert_color = vec4(0.0);
      v_inst_color = vec4(0.0);
      v_material = a_mat;
      v_shadow_pos = vec4(0.0);
      return;
    }
    lp.y *= slod;
    lp.xz *= mix(0.65, 1.0, slod);
  }

  vec4 wp = model * vec4(lp, 1.0);

  if (is_g) {
    vec3 base = model[3].xyz;
    float flex = clamp(a_uv.y, 0.0, 1.0) * a_mat.y;
    float bend = flex * flex * slod;
    if (bend > 0.001) {
      float t = u.sun_color.w;
      vec2 wd = u.wind_params.xy;
      float wl2 = dot(wd, wd);
      wd = (wl2 > 1e-4) ? (wd * inversesqrt(wl2)) : vec2(0.78, 0.62);
      vec2 wp2 = vec2(-wd.y, wd.x);
      float wspd = u.wind_params.z;
      float ph = dot(base.xz, wd) * 0.14 - t * (1.45 + wspd * 0.18);
      float gst = sin(ph) * 0.55 + sin(ph * 2.13 + base.x * 0.27 - base.z * 0.19) * 0.30 + 0.32;
      float amp = (0.08 + wspd * 0.015) * bend;
      float flt = sin(t * 2.9 + base.x * 1.37 + base.z * 0.91) * amp * 0.34;
      vec2 d_xz = wd * (gst * amp) + wp2 * flt;
      for (int k = 0; k < 4; ++k) {
        vec4 ps = u.grass_pushers[k];
        if (ps.w <= 0.01) continue;
        if (abs(base.y - ps.y) > 3.5) continue;
        vec2 dv = wp.xz - ps.xz;
        float d2 = dot(dv, dv);
        if (d2 < ps.w * ps.w) {
          float dl = sqrt(max(d2, 1e-4));
          float pf = clamp(1.0 - dl / ps.w, 0.0, 1.0);
          pf = pf * pf * bend;
          d_xz += (dv / dl) * (pf * 0.85);
          wp.y -= pf * 0.42;
        }
      }
      wp.xz += d_xz;
      wp.y -= min(dot(d_xz, d_xz) * 0.32, 0.28 * bend);
    }
  }

  vec3 wn = cofactor3x3(model) * ln;
  float wl = length(wn);
  wn = (wl > 1e-5) ? (wn / wl) : vec3(0.0, 1.0, 0.0);
  vec3 os = vec3(length(model[0].xyz), length(model[1].xyz), length(model[2].xyz));

  gl_Position = u.view_proj * wp;
  v_world_pos = wp.xyz;
  v_local_pos = is_g ? vec3(slod, 0.0, 0.0) : (lp * os);
  v_world_normal = wn;
  v_uv = a_uv;
  v_vert_color = a_col;
  v_inst_color = a_inst_col;
  v_material = a_mat;
  v_shadow_pos = u.shadow_vp * wp;
}
"#;

pub const FS_OPAQUE_DECLS: &str = r#"
struct PointLight {
  vec4 pos_radius;
  vec4 color_intensity;
};
layout(std140) uniform PointLights {
  PointLight lights[32];
};

uniform highp sampler2DShadow u_shadow_tex;
uniform sampler2D u_noise_tex;
uniform sampler2D u_detail_tex;
uniform sampler2D u_ground_tex;
uniform float u_perf_mode;
"#;

pub const FS_OPAQUE_BODY: &str = r#"
in vec3 v_world_pos;
in vec3 v_local_pos;
in vec3 v_world_normal;
in vec2 v_uv;
in vec4 v_vert_color;
in vec4 v_inst_color;
in vec4 v_material;
in vec4 v_shadow_pos;

out vec4 fragColor;

float sample_shadow_pcf(highp sampler2DShadow stex, vec4 sp, vec2 px, vec3 N, vec3 L, float sf) {
  if (sf <= 0.01) return 1.0;
  vec3 pr = sp.xyz / max(sp.w, 1e-5);
  vec2 uv = pr.xy * 0.5 + 0.5;
  float depth_z = pr.z * 0.5 + 0.5;
  if (uv.x < 0.01 || uv.x > 0.99 || uv.y < 0.01 || uv.y > 0.99 || depth_z <= 0.0 || depth_z >= 1.0) return 1.0;
  vec2 ed = min(uv, 1.0 - uv);
  float bf = smoothstep(0.01, 0.08, min(ed.x, ed.y));
  float slope = 1.0 - max(dot(N, L), 0.0);
  if (u_perf_mode > 0.5) {
    float bias_p = 0.00085 + 0.0024 * slope;
    float ref_p = saturate(depth_z - bias_p);
    vec2 o = vec2(0.85 / 1024.0);
    float acc4 = texture(stex, vec3(uv + vec2(-o.x, -o.y), ref_p))
               + texture(stex, vec3(uv + vec2( o.x, -o.y), ref_p))
               + texture(stex, vec3(uv + vec2(-o.x,  o.y), ref_p))
               + texture(stex, vec3(uv + vec2( o.x,  o.y), ref_p));
    return mix(1.0, acc4 * 0.25, sf * bf);
  }
  float bias = 0.00055 + 0.0018 * slope;
  float ref = saturate(depth_z - bias);
  float ang = fract(52.9829189 * fract(dot(px, vec2(0.06711056, 0.00583715)))) * 6.2831853;
  float acc = 0.0;
  float rad = 2.10 / 2048.0;
  for (int i = 0; i < 12; ++i) {
    float fi = float(i);
    float rr = sqrt((fi + 0.5) * (1.0 / 12.0)) * rad;
    float th = fi * 2.39996323 + ang;
    acc += texture(stex, vec3(uv + vec2(cos(th), sin(th)) * rr, ref));
  }
  return mix(1.0, acc * (1.0 / 12.0), sf * bf);
}

vec3 eval_pbr_light(vec3 N, vec3 V, vec3 L, vec3 rad, vec3 alb, float met, float rgh, float cc) {
  float nl = max(dot(N, L), 0.0);
  if (nl <= 0.0001) return vec3(0.0);
  float nv = max(dot(N, V), 0.001);
  vec3 H = normalize(V + L);
  float nh = max(dot(N, H), 0.0);
  float hv = clamp(dot(H, V), 0.0, 1.0);
  float a = max(rgh * rgh, 0.038);
  float a2 = a * a;
  float dn = nh * nh * (a2 - 1.0) + 1.0;
  float D = a2 / (3.14159265 * dn * dn + 1e-5);
  float k = rgh + 1.0;
  k = (k * k) * 0.125;
  float G = (nv / (nv * (1.0 - k) + k)) * (nl / (nl * (1.0 - k) + k));
  vec3 F0 = mix(vec3(0.04), alb, met);
  float f5 = pow(1.0 - hv, 5.0);
  vec3 F = F0 + (1.0 - F0) * f5;
  vec3 res = (1.0 - F) * (1.0 - met) * alb * 0.31830988 + (D * G * F) / (4.0 * nv * nl + 0.001);
  if (cc > 0.01) {
    float ca2 = 0.015;
    float cdn = nh * nh * (ca2 - 1.0) + 1.0;
    float Dc = ca2 / (3.14159265 * cdn * cdn + 1e-5);
    float Fc = (0.04 + 0.96 * f5) * cc;
    res = res * (1.0 - Fc * 0.35) + vec3(Dc * Fc * 0.24);
  }
  return res * rad * nl;
}

void main() {
  int did = int(round(v_material.w));
  vec3 N = normalize(v_world_normal);
  if (!gl_FrontFacing) N = -N;
  vec3 ce = u.camera_pos.xyz;
  float ca = u.camera_pos.w;
  vec3 tc = ce - v_world_pos;
  float dist = length(tc);
  vec3 V = tc / max(dist, 1e-4);
  vec3 Ls = normalize(u.sun_dir.xyz);
  vec3 sc = to_linear(u.sun_color.rgb);
  float t = u.sun_color.w;
  vec3 alb = to_linear(v_vert_color.rgb * v_inst_color.rgb);
  float met = saturate(v_material.x);
  float rgh = clamp(v_material.y, 0.06, 0.98);
  float ve = (v_vert_color.a < 0.99) ? (1.0 - v_vert_color.a) * 4.0 : 0.0;
  float em = max(v_material.z, 0.0) + ve;
  vec3 x_em = vec3(0.0);
  float ao = 1.0;
  float cc = 0.0;
  vec3 wp = v_world_pos;
  vec3 lp = v_local_pos;
  vec3 pN = normalize(wp - vec3(0.0, -12060.0, 0.0));

  if (did == 0) {
    vec4 nv = texture(u_noise_tex, box_uv(lp, N) * 0.65);
    alb = saturate3(alb * (0.90 + 0.20 * nv.b));
    rgh = clamp(rgh + (nv.r - 0.5) * 0.16, 0.12, 0.94);
    ao = 0.88 + 0.12 * nv.g;
  } else if (did == 1) {
    float rr = length(wp.xz);
    float apron = smoothstep(1250.0, 2600.0, rr);
    vec3 pl = to_linear(u.b_pol.rgb);
    float is_conc = saturate(v_uv.x) * (1.0 - apron);
    float wet_sh = saturate(v_uv.y) * (1.0 - apron);
    float bw = u.b_hor.w;
    float slope = 1.0 - saturate(N.y);
    vec2 rxz = vec2(wp.x * 0.80 - wp.z * 0.60, wp.x * 0.60 + wp.z * 0.80);
    vec4 nm = texture(u_noise_tex, wp.xz * 0.0058);
    vec4 nm2 = texture(u_noise_tex, rxz * 0.0155);
    float mac = mix(nm.r, nm2.r, 0.45);
    vec4 nd = texture(u_noise_tex, wp.xz * 0.036);
    vec4 nf = texture(u_noise_tex, rxz * 0.14);
    vec4 gd = (apron < 0.98) ? sample_ground_2scale(u_ground_tex, wp.xz, dist) : vec4(0.0, 0.0, 0.5, 0.5);
    float ffade = 1.0 - smoothstep(65.0, 260.0, dist);
    float ga = mix(0.5, gd.w, 0.48 + 0.52 * ffade);
    float gh = gd.z;
    vec4 tr = (apron < 0.98) ? tri_samp(u_noise_tex, wp, N, 0.052) : nm;
    vec4 tg = (apron < 0.98) ? tri_samp(u_ground_tex, wp, N, 0.15) : vec4(0.5, 0.5, 0.5, 0.5);
    float strata = (apron < 0.98) ? tri_samp(u_detail_tex, wp * vec3(0.28, 2.2, 0.28), N, 0.06).a : 0.5;
    float rock_h = clamp(tr.g * 0.48 + tg.b * 0.34 + strata * 0.24, 0.0, 1.0);
    vec3 nat = alb;
    float nrgh = 0.86;
    float nao = 1.0;
    float ncc = 0.0;
    vec3 bdust = pl;

    if (bw < 0.04) {
      float rm0 = smoothstep(0.12, 0.42, slope + (mac - 0.5) * 0.16);
      float rock_m = hblend(rm0, gh, rock_h, 0.20);
      float peb = smoothstep(0.66, 0.88, gh);
      float rip = 0.5 + 0.5 * sin(wp.x * 1.15 + wp.z * 0.42 + nd.r * 4.6);
      float scree = smoothstep(0.06, 0.22, slope) * (1.0 - smoothstep(0.28, 0.52, slope));
      vec3 sand = alb * (0.80 + 0.34 * mac) * (0.74 + 0.52 * ga) * (0.94 + 0.12 * rip * ffade);
      sand = mix(sand, sand * vec3(0.72, 0.62, 0.54), peb * 0.46 * ffade);
      vec3 cliff = alb * (0.48 + 0.88 * strata) * (0.46 + 0.52 * tr.g) * (0.76 + 0.44 * tg.a);
      nat = mix(sand, cliff, rock_m) * (1.0 - scree * 0.18 * (1.0 - gh * 0.5));
      nrgh = mix(0.88 - peb * 0.14, 0.72, rock_m) + (ga - 0.5) * 0.18;
      nao = mix(0.76 + 0.24 * gh, 0.54 + 0.46 * tr.a * (0.5 + 0.5 * tg.b), rock_m);
    } else if (bw < 0.115) {
      float rm0 = smoothstep(0.14, 0.40, slope + (nd.r - 0.5) * 0.14);
      float rock_m = hblend(rm0, gh * 0.85, rock_h, 0.18);
      float moss = smoothstep(0.28, 0.76, mac * 0.62 + nm2.g * 0.38);
      vec3 turf = mix(alb * vec3(0.62, 0.82, 0.54), alb * vec3(1.14, 1.02, 0.64), moss) * (0.72 + 0.54 * ga);
      float sm0 = smoothstep(0.50, 0.82, nm2.r * 0.55 + nd.r * 0.45 + slope * 0.55);
      float soil_m = hblend(sm0, gh, 1.0 - gh, 0.22);
      vec3 soil = mix(to_linear(vec3(0.22, 0.16, 0.11)), to_linear(vec3(0.42, 0.40, 0.36)), smoothstep(0.66, 0.88, gh)) * (0.70 + 0.56 * ga);
      vec3 gcol = mix(turf, soil, soil_m * 0.62);
      vec3 lime = to_linear(vec3(0.44, 0.43, 0.39)) * (0.52 + 0.72 * strata) * (0.62 + 0.50 * tg.a);
      nat = mix(gcol, lime, rock_m);
      nrgh = mix(0.88 + (ga - 0.5) * 0.16, 0.70 + (tg.b - 0.5) * 0.18, rock_m);
      nao = mix(0.76 + 0.24 * gh, 0.54 + 0.46 * tr.a * (0.5 + 0.5 * tg.b), rock_m);
      bdust = to_linear(vec3(0.26, 0.34, 0.20));
    } else if (bw < 0.25) {
      float sas = 0.5 + 0.5 * sin(wp.x * 0.24 + wp.z * 0.09 + mac * 5.6 + nd.r * 2.2);
      float drf = 0.5 + 0.5 * sin(wp.x * 0.95 + wp.z * 0.38 + nd.g * 4.0);
      float snow_h = clamp(sas * 0.45 + drf * 0.18 + gh * 0.42, 0.0, 1.0);
      float rm0 = smoothstep(0.16, 0.42, slope + (nd.r - 0.5) * 0.15);
      float rock_m = hblend(rm0, snow_h, rock_h, 0.16);
      vec3 snow = mix(alb * vec3(0.82, 0.90, 1.06), alb * vec3(1.06, 1.07, 1.09), sas * 0.52 + ga * 0.36 + drf * 0.12) * (0.88 + 0.22 * ga);
      vec3 slate = to_linear(vec3(0.22, 0.29, 0.39)) * (0.54 + 0.70 * strata) * (0.62 + 0.48 * tg.a);
      nat = mix(snow, slate, rock_m);
      float gl = step(0.78, gd.w) * step(0.56, nf.b) * (1.0 - rock_m) * pow(max(dot(reflect(-V, N), Ls), 0.0), 36.0);
      x_em += sc * gl * 1.35;
      nrgh = mix(0.46 + (1.0 - ga) * 0.26, 0.66, rock_m);
      ncc = (1.0 - rock_m) * 0.34;
      nao = mix(0.82 + 0.18 * snow_h, 0.54 + 0.46 * tr.a, rock_m);
    } else if (bw < 0.65) {
      float rm0 = smoothstep(0.15, 0.42, slope + (mac - 0.5) * 0.16);
      float rock_m = hblend(rm0, gh, rock_h, 0.18);
      vec2 swp = wp.xz * 0.042 + (nm.rg - 0.5) * 0.10;
      float scrack = 1.0 - smoothstep(0.0, 0.14, texture(u_noise_tex, swp).a);
      vec3 salt = alb * (0.84 + 0.26 * mac) * (1.0 - scrack * 0.34) * (0.80 + 0.38 * ga);
      vec3 canyon = alb * (0.48 + 0.78 * strata) * (0.60 + 0.50 * tg.a);
      nat = mix(salt, canyon, rock_m);
      nrgh = mix(0.64 - scrack * 0.16 + (ga - 0.5) * 0.18, 0.76, rock_m);
      ncc = (1.0 - rock_m) * 0.24;
      nao = mix(clamp(0.86 + 0.14 * gh - scrack * 0.32, 0.3, 1.0), 0.56 + 0.44 * tr.a, rock_m);
    } else {
      float rm0 = smoothstep(0.14, 0.40, slope + (mac - 0.5) * 0.12);
      float rock_m = hblend(rm0, gh, rock_h, 0.18);
      float crack = 1.0 - smoothstep(0.02, 0.16, texture(u_noise_tex, wp.xz * 0.048 + (nm.rg - 0.5) * 0.12).a);
      vec3 ash = alb * (0.58 + 0.68 * ga) * (0.80 + 0.34 * mac);
      vec3 bas = alb * (0.44 + 0.50 * tr.g) * (0.58 + 0.56 * strata) * (0.72 + 0.46 * tg.a) * (1.0 - crack * 0.38);
      nat = mix(ash, bas * 0.72, rock_m);
      float emb = crack * smoothstep(0.24, 0.50, slope) * smoothstep(0.36, 0.68, mac) * (1.0 - is_conc) * (1.0 - apron) * (0.78 + 0.22 * sin(t * 2.1 + mac * 10.0));
      x_em += mix(vec3(1.6, 0.22, 0.02), vec3(3.4, 1.15, 0.12), crack) * emb;
      nrgh = mix(0.90 + (ga - 0.5) * 0.14, 0.56 + (tg.b - 0.5) * 0.18, rock_m);
      nao = mix(0.76 + 0.24 * gh, 0.48 + 0.52 * tr.a, rock_m);
    }

    vec2 ccell = floor(wp.xz * 0.25);
    vec2 cf = fract(wp.xz * 0.25) - 0.5;
    vec2 cg = abs(cf);
    float cedge = max(cg.x, cg.y);
    float cse = smoothstep(0.464, 0.493, cedge);
    float cbev = smoothstep(0.425, 0.466, cedge) * (1.0 - cse);
    float ctile = (hash21(ccell) - 0.5) * 0.18;
    float cgrit = (ga - 0.5) * 0.22 + (nd.r - 0.5) * 0.10;
    float dustm = hblend(smoothstep(0.44, 0.86, nd.g * 0.60 + cbev * 0.55), gh, 0.55, 0.22) * 0.28;
    float scuff = smoothstep(0.52, 0.88, nm.g * 0.5 + nd.b * 0.5) * 0.16;
    vec3 conc = mix(saturate3(alb * (0.96 + ctile - cse * 0.52 - scuff + cgrit) + cbev * 0.03), bdust * 0.86, dustm);
    float crgh = clamp(0.68 + cse * 0.22 + scuff * 0.30 + dustm * 0.26 + (nm.r - 0.5) * 0.18 - (ga - 0.5) * 0.20, 0.34, 0.95);
    alb = mix(nat, conc, is_conc);
    rgh = clamp(mix(nrgh, crgh, is_conc) + u.b_pol.w, 0.24, 0.96);
    ao = mix(nao, clamp(0.88 + 0.12 * gh - cse * 0.44 - scuff * 0.24, 0.2, 1.0), is_conc);
    cc = mix(ncc, 0.10 * (1.0 - cse) * (1.0 - dustm), is_conc);
    if (wet_sh > 0.01 && bw < 0.65) {
      alb *= 1.0 - wet_sh * 0.34;
      rgh = mix(rgh, 0.18, wet_sh * 0.78);
      cc = max(cc, wet_sh * 0.70);
    }
    float halt = smoothstep(900.0, 2200.0, ca);
    alb = mix(alb, max(alb, pl * (0.76 + 0.32 * mac)), halt * smoothstep(650.0, 1750.0, rr) * 0.76);
    alb = mix(alb, pl * (0.86 + 0.28 * mac), smoothstep(1800.0, 5200.0, rr) * 0.80);
    ao = mix(ao, 1.0, apron);
    if (apron < 0.96) {
      float gns = mix(0.56, 0.24, is_conc) * (0.45 + 0.55 * ffade) * (1.0 - apron);
      vec2 cbv = (cg.x > cg.y ? vec2(sign(cf.x), 0.0) : vec2(0.0, sign(cf.y))) * (cbev * 0.28 * is_conc);
      vec3 g_n = normalize(N + vec3(gd.x * gns + cbv.x, 0.0, gd.y * gns + cbv.y));
      vec3 t_n = tri_norm(u_ground_tex, wp, tri_norm(u_detail_tex, wp, N, 0.065, 0.26 * (1.0 - apron)), 0.16, (0.48 + 0.38 * slope) * (1.0 - apron));
      float sw = smoothstep(0.16, 0.44, slope) * (1.0 - is_conc);
      N = normalize(mix(mix(g_n, t_n, sw), pN, apron));
    } else {
      N = pN;
    }
  } else if (did == 2 || did == 15) {
    float is_arm = (did == 15) ? 1.0 : 0.0;
    float psc = mix(0.30, 1.45, is_arm);
    vec2 uv = box_uv(lp, N) * psc;
    vec2 fu = fract(uv);
    vec2 fc = fu - 0.5;
    vec2 gp = abs(fc);
    float edge = max(gp.x, gp.y);
    float seam = smoothstep(0.468, 0.494, edge);
    float bevel = smoothstep(0.436, 0.470, edge) * (1.0 - seam);
    vec2 cdist = min(abs(fu - vec2(0.08)), abs(fu - vec2(0.92)));
    float rdot = (1.0 - smoothstep(0.012, 0.026, length(cdist))) * (1.0 - seam) * (1.0 - is_arm * 0.4);
    float pt = (hash21(floor(uv) + floor(dot(lp, N) * psc)) - 0.5) * mix(0.12, 0.07, is_arm);
    vec4 dtv = texture(u_detail_tex, uv * 1.15);
    vec4 gtv = texture(u_ground_tex, uv * 1.65);
    vec4 nv = texture(u_noise_tex, uv * 0.85);
    float streak = smoothstep(0.48, 0.90, texture(u_detail_tex, vec2(lp.x * 0.35, lp.y * 0.09)).a) * (1.0 - abs(N.y)) * 0.12 * (1.0 - is_arm);
    float wear = bevel * smoothstep(0.48, 0.82, nv.b) * 0.26;
    float base_ao = mix(1.0, smoothstep(0.0, 1.35, abs(lp.y)) * 0.26 + 0.74, 1.0 - abs(N.y));
    alb = saturate3(alb * (1.0 + pt) * (1.0 - seam * 0.38 - rdot * 0.30 - streak) + wear * mix(vec3(0.30), vec3(0.50), met) * 0.32);
    alb *= 0.90 + 0.14 * dtv.a + 0.06 * (gtv.a - 0.5);
    rgh = clamp(rgh + seam * 0.24 - wear * 0.20 + (dtv.a - 0.5) * 0.16 + (gtv.a - 0.5) * 0.08 + streak * 0.20, 0.12, 0.92);
    ao = (1.0 - seam * 0.30 - rdot * 0.18) * base_ao * (0.86 + 0.14 * dtv.b);
    cc = mix(0.12, 0.62, is_arm) * (1.0 - seam * 0.8);
    vec2 bv2 = (gp.x > gp.y ? vec2(sign(fc.x), 0.0) : vec2(0.0, sign(fc.y))) * (bevel * mix(0.16, 0.10, is_arm));
    vec2 mn2 = (dtv.rg * 2.0 - 1.0) * mix(0.055, 0.04, is_arm) + (gtv.rg * 2.0 - 1.0) * mix(0.045, 0.025, is_arm) + bv2;
    vec3 aN = abs(N);
    vec3 b_off = (aN.y > 0.5) ? vec3(mn2.x, 0.0, mn2.y) : ((aN.x > 0.5) ? vec3(0.0, mn2.y, mn2.x) : vec3(mn2.x, mn2.y, 0.0));
    N = normalize(N + b_off);
  } else if (did == 3) {
    float scan = 0.86 + 0.14 * sin(wp.y * 4.5 - t * 11.0);
    em = max(em, 2.2) * scan;
    x_em += alb * (1.2 + 1.5 * pow(max(1.0 - max(dot(N, V), 0.0), 0.0), 2.2));
  } else if (did == 4) {
    float daa = 1.0 - smoothstep(900.0, 2600.0, dist);
    vec3 mg = abs(fract(lp * 0.036) - 0.5);
    vec3 sg = abs(fract(lp * 0.14) - 0.5);
    float ms = smoothstep(0.464, 0.495, max(mg.x, mg.z)) * (0.45 + 0.55 * daa);
    float ss = smoothstep(0.472, 0.496, max(sg.x, sg.z)) * 0.45 * daa;
    float pv = (hash31(floor(lp * 0.036)) - 0.5) * 0.16;
    float flk = smoothstep(0.55, 0.85, 1.0 - abs(N.y));
    float tr = (1.0 - smoothstep(3.0, 10.0, abs(lp.y))) * flk;
    vec4 dt = texture(u_detail_tex, box_uv(lp, N) * 0.08);
    alb = saturate3(alb * (1.0 + pv) * (0.90 + 0.16 * dt.a) * (1.0 - ms * 0.38 - ss * 0.20 - tr * 0.44));
    ao = (1.0 - ms * 0.32 - ss * 0.16 - tr * 0.34) * (0.86 + 0.14 * dt.b);
    rgh = clamp(rgh + ms * 0.18 + (dt.a - 0.5) * 0.16, 0.18, 0.88);
    cc = 0.22 * (1.0 - ms);
    N = dom_norm(u_detail_tex, lp, N, 0.09, 0.10 * daa);
    float db = exp(-pow((abs(lp.y) - 6.0) * 0.28, 2.0)) + 0.65 * exp(-pow((lp.y - 22.0) * 0.32, 2.0));
    float ds = smoothstep(0.36, 0.48, 0.5 - abs(fract(lp.y * 0.22) - 0.5));
    float wid = hash31(floor(vec3(lp.x * 0.16, lp.y * 0.22, lp.z * 0.16)));
    float dz = smoothstep(0.18, 0.30, fract(lp.z * 0.16)) * (1.0 - smoothstep(0.74, 0.86, fract(lp.z * 0.16)));
    float dx = smoothstep(0.18, 0.30, fract(lp.x * 0.16)) * (1.0 - smoothstep(0.74, 0.86, fract(lp.x * 0.16)));
    float wm = flk * saturate(db) * ds * step(0.72, wid) * max(dz, dx) * (0.35 + 0.65 * daa);
    x_em += mix(vec3(1.0, 0.74, 0.34), vec3(0.32, 0.86, 1.0), step(0.88, wid)) * wm * 1.85;
  } else if (did == 6) {
    vec3 dir = normalize(lp);
    vec4 cn = tri_samp(u_noise_tex, dir, dir, 2.4);
    vec4 dn = tri_samp(u_noise_tex, dir + vec3(0.2, 0.1, 0.3), dir, 7.2);
    float pole_des = smoothstep(0.76, 0.94, dir.y);
    float ct = u.b_ocn.w;
    float coast = cn.r + (dn.b - 0.48) * 0.34 + pole_des * 0.32;
    float lm = smoothstep(ct - 0.02, ct + 0.02, coast);
    float shw = smoothstep(ct - 0.09, ct - 0.015, coast) * (1.0 - lm);
    vec3 oc0 = u.b_ocn.rgb;
    vec3 oc = mix(oc0 * 0.65, oc0 * 2.8 + vec3(0.01, 0.06, 0.09), shw * 0.92 + dn.g * 0.18);
    vec3 hi = alb * (0.58 + 0.62 * dn.b) * (0.78 + 0.34 * cn.g);
    vec3 surf = mix(oc, hi, lm);
    surf = mix(surf, to_linear(u.b_pol.rgb) * (0.66 + 0.54 * dn.b) * (0.86 + 0.24 * cn.g), pole_des * 0.78);
    vec3 cp = dir + vec3(t * 0.0020, 0.0, -t * 0.0013);
    float cw1 = tri_samp(u_noise_tex, cp, dir, 2.9).r;
    float cw2 = tri_samp(u_noise_tex, cp * 1.9 + vec3(0.3, 0.2, 0.1), dir, 5.0).b;
    float cld = smoothstep(0.46, 0.78, cw1 * 0.58 + cw2 * 0.44) * (1.0 - pole_des * 0.62);
    float csh = smoothstep(0.46, 0.78, tri_samp(u_noise_tex, cp - Ls * 0.022, dir, 2.9).r * 0.58 + 0.20) * (1.0 - pole_des * 0.62);
    surf *= 1.0 - csh * (1.0 - cld) * 0.40;
    surf = mix(surf, vec3(0.94, 0.96, 1.0), cld * 0.74);
    vec3 pnorm = tri_norm(u_detail_tex, dir, N, 6.8, 0.58 * lm * (1.0 - cld));
    float nl = dot(pnorm, Ls);
    float day = smoothstep(-0.18, 0.28, nl);
    float sun_set = exp(-pow((nl - 0.02) * 7.5, 2.0));
    float ospec = pow(max(dot(N, normalize(V + Ls)), 0.0), 64.0) * (1.0 - lm) * (1.0 - cld) * day * 1.05;
    float nv = clamp(dot(N, V), 0.0, 1.0);
    float rim = pow(max(1.0 - nv, 0.0), 4.6) * (1.0 - smoothstep(0.03, 0.48, nv));
    float llit = smoothstep(-0.22, 0.35, nl);
    vec3 rlimb = mix(vec3(0.06, 0.52, 2.10), u.b_hor.rgb * 2.8, 0.30) * rim * (0.24 + 2.15 * llit);
    vec3 slimb = vec3(1.10, 0.30, 0.06) * sun_set * (0.10 + 0.48 * rim);
    vec3 lav = oc0 * (1.0 - lm) * (1.0 - cld) * smoothstep(0.7, 0.95, u.b_hor.w) * 1.35;
    fragColor = vec4(surf * (sc * max(nl, 0.0) * 2.15 + vec3(0.012, 0.024, 0.055)) + sc * ospec + rlimb + slimb + lav, 1.0);
    return;
  } else if (did == 8) {
    vec2 u1 = wp.xz * 0.028 + vec2(t * 0.016, t * 0.010);
    vec2 u2 = wp.xz * 0.072 - vec2(t * 0.012, -t * 0.018);
    vec2 u3 = wp.xz * 0.0085 + vec2(t * 0.005, -t * 0.004);
    vec2 w1 = texture(u_detail_tex, u1).rg * 2.0 - 1.0;
    vec2 w2 = texture(u_detail_tex, u2).rg * 2.0 - 1.0;
    float nm = texture(u_noise_tex, u3).r;
    float foam = texture(u_noise_tex, u2 * 1.3).b;
    N = normalize(vec3((w1.x + w2.x * 0.60) * 0.19, 1.0, (w1.y + w2.y * 0.60) * 0.19));
    float nv = clamp(dot(N, V), 0.0, 1.0);
    float fres = 0.02 + 0.98 * pow(max(1.0 - nv, 0.0), 4.2);
    vec3 R = reflect(-V, N);
    vec3 sky_r = compute_atmo_sky(normalize(vec3(R.x, max(R.y, 0.03), R.z)), Ls, sc, ca, u.b_zen.rgb, u.b_hor.rgb);
    vec3 deep = to_linear(vec3(0.018, 0.11, 0.20));
    vec3 shal = to_linear(vec3(0.06, 0.30, 0.36));
    alb = mix(deep, shal, nm * 0.65 + 0.35 * (1.0 - nv));
    float nh = max(dot(N, normalize(V + Ls)), 0.0);
    float glint = pow(nh, 420.0) * 3.8 + pow(nh, 72.0) * 0.22;
    float fcr = smoothstep(0.76, 0.92, foam * nm * 1.35) * 0.22;
    vec3 col = mix(alb * (sc * 0.52 + u.b_zen.rgb * 0.72 + u.b_hor.rgb * 0.32), sky_r * 0.76, fres * 0.82) + sc * glint + vec3(0.70, 0.82, 0.90) * fcr;
    fragColor = vec4(apply_aerial_fog(col, wp, ce, ca, dist, Ls, sc), 1.0);
    return;
  } else if (did == 9) {
    vec4 n1 = texture(u_noise_tex, wp.xz * 0.032);
    vec4 n2 = texture(u_noise_tex, wp.xz * 0.14);
    float cr = 1.0 - smoothstep(0.0, 0.12, n1.a);
    float frost = smoothstep(0.42, 0.78, n2.r * 0.7 + n1.r * 0.3);
    alb = mix(to_linear(vec3(0.22, 0.50, 0.72)), to_linear(vec3(0.80, 0.90, 0.97)), frost * 0.55 + cr * 0.78);
    rgh = mix(0.09, 0.62, frost * 0.72 + cr * 0.85);
    met = 0.05;
    cc = mix(0.90, 0.18, frost);
    ao = 1.0 - cr * 0.22;
    N = dom_norm(u_detail_tex, wp, N, 0.085, 0.18 + cr * 0.26);
  } else if (did == 10) {
    vec2 wpv = wp.xz * 0.008;
    vec2 warp = (texture(u_noise_tex, wpv + vec2(t * 0.002, 0.0)).rg - 0.5) * 0.30;
    vec2 lv1 = wp.xz * 0.011 + warp + vec2(t * 0.005, -t * 0.003);
    vec2 lv2 = wp.xz * 0.029 - warp * 0.8 - vec2(t * 0.008, t * 0.005);
    vec4 c1 = texture(u_noise_tex, lv1);
    vec4 c2 = texture(u_noise_tex, lv2);
    float edge = min(c1.a, c2.a * 1.18);
    float river = 1.0 - smoothstep(0.20, 0.46, c1.r * 0.66 + c2.r * 0.34);
    float seam = max(1.0 - smoothstep(0.03, 0.22, edge), river * 0.95);
    float pulse = 0.84 + 0.20 * sin(t * 1.8 + c1.r * 10.0);
    float heat = saturate(seam * pulse);
    vec3 mag = mix(vec3(0.75, 0.06, 0.01), vec3(3.2, 0.72, 0.04), smoothstep(0.18, 0.62, heat));
    mag = mix(mag, vec3(5.0, 2.8, 0.80), smoothstep(0.72, 1.0, heat));
    vec3 crust = to_linear(vec3(0.042, 0.034, 0.036)) * (0.62 + 0.64 * c2.b);
    vec3 cn = dom_norm(u_detail_tex, wp, N, 0.07, 0.44);
    float csun = max(dot(cn, Ls), 0.0) * 0.45 + 0.08;
    fragColor = vec4(apply_aerial_fog(crust * sc * csun + mag * smoothstep(0.08, 0.92, heat), wp, ce, ca, dist, Ls, sc), 1.0);
    return;
  } else if (did == 11) {
    vec3 bp = vec3(lp.x * 2.2, lp.y * 0.30, lp.z * 2.2);
    float gr = texture(u_detail_tex, box_uv(bp, N) * 0.55).a;
    alb = saturate3(alb * (0.62 + 0.68 * gr));
    rgh = clamp(0.84 + (0.5 - gr) * 0.22, 0.68, 0.98);
    ao = 0.58 + 0.42 * gr;
    N = dom_norm(u_detail_tex, bp, N, 0.75, 0.42);
  } else if (did == 12) {
    vec4 nv = tri_samp(u_noise_tex, wp, N, 0.34);
    alb = saturate3(alb * (0.76 + 0.42 * nv.b) * mix(vec3(0.92, 0.98, 0.88), vec3(1.12, 1.04, 0.84), nv.r));
    rgh = clamp(0.64 + (nv.b - 0.5) * 0.24, 0.42, 0.90);
    ao = 0.62 + 0.38 * nv.g;
    cc = 0.14;
    N = tri_norm(u_detail_tex, wp, N, 0.46, 0.36);
    x_em += alb * sc * (pow(saturate(dot(-V, Ls)), 2.6) * 0.42 + 0.12 * saturate(dot(-N, Ls)));
  } else if (did == 13) {
    vec4 n1 = tri_samp(u_noise_tex, lp, N, 0.32);
    float n2_b = texture(u_noise_tex, box_uv(lp, N) * 0.95).b;
    vec4 dt = tri_samp(u_detail_tex, lp, N, 0.52);
    vec4 tg = tri_samp(u_ground_tex, lp, N, 0.42);
    float frac = 1.0 - smoothstep(0.0, 0.14, n1.a);
    alb = saturate3(alb * (0.70 + 0.46 * tg.a) * (1.0 - frac * 0.42) * (0.86 + 0.24 * dt.a));
    float top = hblend(smoothstep(0.56, 0.86, N.y), tg.b, 0.62, 0.18);
    float bw = u.b_hor.w;
    vec3 cap = (bw >= 0.04 && bw < 0.115) ? to_linear(vec3(0.24, 0.34, 0.18))
             : ((bw >= 0.115 && bw < 0.25) ? to_linear(vec3(0.86, 0.92, 0.98))
                                           : to_linear(u.b_pol.rgb) * 0.82);
    alb = mix(alb, cap * (0.78 + 0.38 * tg.a), top * ((bw >= 0.115 && bw < 0.25) ? 0.72 : 0.34));
    x_em += sc * (step(0.88, n2_b) * pow(max(dot(reflect(-V, N), Ls), 0.0), 40.0) * 0.55);
    rgh = clamp(rgh + (tg.a - 0.5) * 0.24 - frac * 0.1, 0.34, 0.96);
    ao = (0.64 + 0.36 * dt.b) * (0.76 + 0.24 * tg.b) * (1.0 - frac * 0.36);
    vec2 rn2 = (dt.rg * 2.0 - 1.0) * 0.32 + (tg.rg * 2.0 - 1.0) * 0.48;
    vec3 aN = abs(N);
    vec3 r_off = (aN.y > 0.5) ? vec3(rn2.x, 0.0, rn2.y)
               : ((aN.x > 0.5) ? vec3(0.0, rn2.y, rn2.x) : vec3(rn2.x, rn2.y, 0.0));
    N = normalize(N + r_off);
  } else if (did == 14) {
    if (N.y > 0.5) {
      vec2 cell = floor(wp.xz * 0.5);
      vec2 fg = abs(fract(wp.xz * 0.5) - 0.5);
      float e = max(fg.x, fg.y);
      float seam = smoothstep(0.455, 0.492, e);
      float rib = step(0.28, e) * (1.0 - seam);
      vec2 gr = abs(fract(wp.xz * 4.0) - 0.5);
      float slot = smoothstep(0.32, 0.44, max(gr.x, gr.y)) * (1.0 - rib) * (1.0 - seam);
      vec4 d1 = texture(u_detail_tex, wp.xz * 0.42);
      vec4 n1 = texture(u_noise_tex, wp.xz * 0.24);
      vec4 g1 = texture(u_ground_tex, wp.xz * 0.85);
      float pv = (hash21(cell) - 0.5) * 0.12;
      float wear = smoothstep(0.45, 0.82, n1.r) * 0.22;
      alb = saturate3(alb * (1.0 + pv) * (0.90 + 0.16 * d1.a + 0.06 * (g1.a - 0.5)) * (1.0 - seam * 0.46 - slot * 0.22) + wear * 0.04);
      rgh = clamp(0.22 + seam * 0.38 + slot * 0.26 + (d1.a - 0.5) * 0.18 - wear * 0.12, 0.12, 0.86);
      met = max(met, 0.68);
      cc = 0.44 * (1.0 - seam);
      ao = 1.0 - seam * 0.38 - slot * 0.24;
      vec2 fn2 = (d1.rg * 2.0 - 1.0) * (0.06 + slot * 0.12) + (g1.rg * 2.0 - 1.0) * 0.04;
      N = normalize(N + vec3(fn2.x, 0.0, fn2.y));
    } else if (N.y < -0.5) {
      vec2 cg = abs(fract(wp.xz * 0.25) - 0.5);
      float rib = smoothstep(0.36, 0.44, max(cg.x, cg.y));
      alb = saturate3(alb * mix(0.76, 1.12, rib));
      rgh = mix(0.68, 0.34, rib);
      met = mix(0.28, 0.62, rib);
      ao = mix(0.78, 1.0, rib);
    } else {
      float gr = texture(u_detail_tex, box_uv(wp, N) * 0.55).a;
      alb = saturate3(alb * (0.90 + 0.16 * gr));
      rgh = clamp(rgh + (gr - 0.5) * 0.14, 0.20, 0.85);
    }
  }

  float sh = (u.sun_dir.w <= 0.01) ? 1.0
           : ((dot(N, Ls) <= 0.001) ? (1.0 - u.sun_dir.w) : sample_shadow_pcf(u_shadow_tex, v_shadow_pos, gl_FragCoord.xy, N, Ls, u.sun_dir.w));
  int wk = int(round(u.w_params.x));
  float wi = u.w_params.y;
  float wl = u.w_params.z;
  float wet = u.w_params.w;

  if (wet > 0.01 && did != 3) {
    float uw = wet * saturate(N.y * 1.4 - 0.15) * mix(0.22, 1.0, sh);
    rgh = mix(rgh, 0.12, uw * 0.80);
    cc = max(cc, uw * 0.82);
    alb *= 1.0 - uw * 0.22;
  }

  vec3 Lo = eval_pbr_light(N, V, Ls, sc * (3.3 * (1.0 - wi * 0.50)), alb, met, rgh, cc) * sh;
  float st = smoothstep(900.0, 2700.0, ca);
  vec3 wcol = weather_fog_col(wk, u.b_hor.rgb);
  vec3 samb = mix(mix(u.b_zen.rgb * 0.64 + u.b_hor.rgb * 0.42, wcol * 0.85, wi * 0.62), vec3(0.015, 0.028, 0.064), st) * mix(mix(0.42, 1.0, sh), 1.0, st);
  vec3 gamb = mix(to_linear(u.b_pol.rgb) * 0.22, vec3(0.038, 0.11, 0.26), st);
  Lo += mix(gamb, samb, N.y * 0.5 + 0.5) * alb * (1.0 - met * 0.72) * ao;

  vec3 R = reflect(-V, N);
  vec3 F0 = mix(vec3(0.04), alb, met);
  vec3 Fibl = F0 + (max(vec3(1.0 - rgh), F0) - F0) * pow(max(1.0 - max(dot(N, V), 0.0), 0.0), 5.0);
  vec3 sky_bounce = mix(gamb * 0.85, samb * 1.50 + sc * pow(max(dot(R, Ls), 0.0), 4.0) * 0.40 * (1.0 - wi * 0.7), saturate(R.y * 0.5 + 0.5));
  Lo += sky_bounce * (Fibl * (1.0 - rgh * 0.68) + cc * 0.26) * ao * 0.76;

  if (wl > 0.01) {
    vec3 lc_col = mix(vec3(0.68, 0.84, 1.20), vec3(1.20, 0.52, 0.22), step(3.5, u.w_params.x));
    Lo += alb * lc_col * (wl * (0.24 + 0.44 * saturate(N.y)) * (1.0 - met * 0.6));
  }

  int light_n = min(int(u.fx_params.w + 0.5), 32);
  if (light_n > 0) {
    for (int i = 0; i < 32; ++i) {
      if (i >= light_n) break;
      vec3 to_l = lights[i].pos_radius.xyz - wp;
      float rad = max(lights[i].pos_radius.w, 1.0);
      float d2 = dot(to_l, to_l);
      if (d2 >= rad * rad) continue;
      float d = sqrt(max(d2, 1e-4));
      float fl = saturate(1.0 - d / rad);
      float att = (fl * fl) / (1.0 + 0.028 * d2);
      Lo += eval_pbr_light(N, V, to_l / d, to_linear(lights[i].color_intensity.rgb) * (lights[i].color_intensity.w * att * 2.6), alb, met, rgh, cc);
    }
  }

  Lo += alb * em + x_em;
  if (did != 3) {
    Lo = apply_aerial_fog(Lo, wp, ce, ca, dist, Ls, sc);
  }
  if (did == 1 && ca > 1500.0) {
    float ov = smoothstep(1500.0, 3000.0, ca);
    float nv = clamp(dot(pN, V), 0.0, 1.0);
    float rim = pow(max(1.0 - nv, 0.0), 5.2) * (1.0 - smoothstep(0.04, 0.46, nv));
    Lo += mix(vec3(0.05, 0.48, 1.95), u.b_hor.rgb * 2.6, 0.30) * rim * ov * 1.8;
  }
  fragColor = vec4(Lo, 1.0);
}
"#;

pub const FS_GRASS_BODY: &str = r#"
in vec3 v_world_pos;
in vec3 v_local_pos;
in vec3 v_world_normal;
in vec2 v_uv;
in vec4 v_vert_color;
in vec4 v_inst_color;
in vec4 v_material;
in vec4 v_shadow_pos;

out vec4 fragColor;

float sample_shadow_pcf(highp sampler2DShadow stex, vec4 sp, vec2 px, vec3 N, vec3 L, float sf) {
  if (sf <= 0.01) return 1.0;
  vec3 pr = sp.xyz / max(sp.w, 1e-5);
  vec2 uv = pr.xy * 0.5 + 0.5;
  float depth_z = pr.z * 0.5 + 0.5;
  if (uv.x < 0.01 || uv.x > 0.99 || uv.y < 0.01 || uv.y > 0.99 || depth_z <= 0.0 || depth_z >= 1.0) return 1.0;
  vec2 ed = min(uv, 1.0 - uv);
  float bf = smoothstep(0.01, 0.08, min(ed.x, ed.y));
  float slope = 1.0 - max(dot(N, L), 0.0);
  if (u_perf_mode > 0.5) {
    float bias_p = 0.00085 + 0.0024 * slope;
    float ref_p = saturate(depth_z - bias_p);
    vec2 o = vec2(0.85 / 1024.0);
    float acc4 = texture(stex, vec3(uv + vec2(-o.x, -o.y), ref_p))
               + texture(stex, vec3(uv + vec2( o.x, -o.y), ref_p))
               + texture(stex, vec3(uv + vec2(-o.x,  o.y), ref_p))
               + texture(stex, vec3(uv + vec2( o.x,  o.y), ref_p));
    return mix(1.0, acc4 * 0.25, sf * bf);
  }
  float bias = 0.00055 + 0.0018 * slope;
  float ref = saturate(depth_z - bias);
  float ang = fract(52.9829189 * fract(dot(px, vec2(0.06711056, 0.00583715)))) * 6.2831853;
  float acc = 0.0;
  float rad = 2.10 / 2048.0;
  for (int i = 0; i < 12; ++i) {
    float fi = float(i);
    float rr = sqrt((fi + 0.5) * (1.0 / 12.0)) * rad;
    float th = fi * 2.39996323 + ang;
    acc += texture(stex, vec3(uv + vec2(cos(th), sin(th)) * rr, ref));
  }
  return mix(1.0, acc * (1.0 / 12.0), sf * bf);
}

vec3 eval_pbr_light(vec3 N, vec3 V, vec3 L, vec3 rad, vec3 alb, float rgh, float cc) {
  float nl = max(dot(N, L), 0.0);
  if (nl <= 0.0001) return vec3(0.0);
  float nv = max(dot(N, V), 0.001);
  vec3 H = normalize(V + L);
  float nh = max(dot(N, H), 0.0);
  float hv = clamp(dot(H, V), 0.0, 1.0);
  float a = max(rgh * rgh, 0.038);
  float a2 = a * a;
  float dn = nh * nh * (a2 - 1.0) + 1.0;
  float D = a2 / (3.14159265 * dn * dn + 1e-5);
  float k = rgh + 1.0;
  k = (k * k) * 0.125;
  float G = (nv / (nv * (1.0 - k) + k)) * (nl / (nl * (1.0 - k) + k));
  float f5 = pow(1.0 - hv, 5.0);
  vec3 F = vec3(0.04 + 0.96 * f5);
  vec3 res = (1.0 - F) * alb * 0.31830988 + (D * G * F) / (4.0 * nv * nl + 0.001);
  if (cc > 0.01) {
    float ca2 = 0.015;
    float cdn = nh * nh * (ca2 - 1.0) + 1.0;
    float Dc = ca2 / (3.14159265 * cdn * cdn + 1e-5);
    float Fc = (0.04 + 0.96 * f5) * cc;
    res = res * (1.0 - Fc * 0.35) + vec3(Dc * Fc * 0.24);
  }
  return res * rad * nl;
}

void main() {
  float slod = v_local_pos.x;
  if (slod < 0.38) {
    float ign = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
    if (smoothstep(0.02, 0.38, slod) < ign) discard;
  }

  vec3 wp = v_world_pos;
  vec3 ce = u.camera_pos.xyz;
  float ca = u.camera_pos.w;
  vec3 tc = ce - wp;
  float dist = length(tc);
  vec3 V = tc / max(dist, 1e-4);
  vec3 Ls = normalize(u.sun_dir.xyz);
  vec3 sc = to_linear(u.sun_color.rgb);
  float t = u.sun_color.w;

  float mode = v_inst_color.a;
  float acc = smoothstep(0.55, 0.85, v_uv.x);
  float hv = saturate(v_uv.y);
  float mac = texture(u_noise_tex, wp.xz * 0.022).r;
  vec3 vc = v_vert_color.rgb;
  vec3 ic = v_inst_color.rgb;
  vec3 alb;
  float g_sss = 0.0;
  vec3 x_em = vec3(0.0);

  if (mode < 0.30) {
    alb = to_linear(vc * ic) * (0.86 + 0.26 * mac);
    g_sss = hv;
  } else if (mode < 0.65) {
    alb = mix(to_linear(vc * vec3(0.44, 0.62, 0.32)), to_linear(vc * ic), acc) * (0.90 + 0.18 * mac);
    g_sss = hv * 0.75;
  } else if (mode < 0.90) {
    vec3 stc = (u.b_hor.w > 0.65) ? vec3(0.14, 0.13, 0.13) : vec3(0.38, 0.29, 0.21);
    alb = mix(to_linear(vc * stc), to_linear(vc * ic), acc) * (0.88 + 0.22 * mac);
    g_sss = hv * 0.35;
  } else {
    vec3 bc = (u.b_hor.w > 0.65)
      ? to_linear(vc * vec3(0.24, 0.19, 0.18) * (0.78 + 0.44 * texture(u_ground_tex, wp.xz * 0.85).a))
      : to_linear(vc * ic * 0.86);
    vec3 nc = to_linear(vc * ic);
    alb = mix(bc, nc, acc);
    if (v_material.z > 0.01) {
      float pls = 0.78 + 0.22 * sin(t * 2.4 + wp.x * 0.7 + wp.z * 0.5);
      x_em += nc * (v_material.z * acc * acc * pls);
    }
  }

  float rgh = clamp(0.74 - hv * 0.16, 0.46, 0.90);
  float ao = mix(0.68, 1.0, saturate(hv * 1.25));
  float cc = 0.0;
  vec3 N = normalize(mix(normalize(v_world_normal), vec3(0.0, 1.0, 0.0), 0.65));

  float sh = (u.sun_dir.w <= 0.01) ? 1.0
           : ((dot(N, Ls) <= 0.001) ? (1.0 - u.sun_dir.w) : sample_shadow_pcf(u_shadow_tex, v_shadow_pos, gl_FragCoord.xy, N, Ls, u.sun_dir.w));
  int wk = int(round(u.w_params.x));
  float wi = u.w_params.y;
  float wl = u.w_params.z;
  float wet = u.w_params.w;

  if (g_sss > 0.01) {
    x_em += alb * sc * (pow(saturate(dot(-V, Ls)), 3.0) * 0.36 + 0.10 * saturate(Ls.y)) * g_sss * sh * (1.0 - wi * 0.5);
  }
  if (wet > 0.01) {
    float uw = wet * saturate(N.y * 1.4 - 0.15) * mix(0.22, 1.0, sh);
    rgh = mix(rgh, 0.12, uw * 0.80);
    cc = max(cc, uw * 0.82);
    alb *= 1.0 - uw * 0.22;
  }

  vec3 Lo = eval_pbr_light(N, V, Ls, sc * (3.3 * (1.0 - wi * 0.50)), alb, rgh, cc) * sh;
  float st = smoothstep(900.0, 2700.0, ca);
  vec3 wcol = weather_fog_col(wk, u.b_hor.rgb);
  vec3 samb = mix(mix(u.b_zen.rgb * 0.64 + u.b_hor.rgb * 0.42, wcol * 0.85, wi * 0.62), vec3(0.015, 0.028, 0.064), st) * mix(mix(0.42, 1.0, sh), 1.0, st);
  vec3 gamb = mix(to_linear(u.b_pol.rgb) * 0.22, vec3(0.038, 0.11, 0.26), st);
  Lo += mix(gamb, samb, N.y * 0.5 + 0.5) * alb * ao;

  vec3 R = reflect(-V, N);
  vec3 Fibl = vec3(0.04) + (max(vec3(1.0 - rgh), vec3(0.04)) - vec3(0.04)) * pow(max(1.0 - max(dot(N, V), 0.0), 0.0), 5.0);
  vec3 sky_bounce = mix(gamb * 0.85, samb * 1.50 + sc * pow(max(dot(R, Ls), 0.0), 4.0) * 0.40 * (1.0 - wi * 0.7), saturate(R.y * 0.5 + 0.5));
  Lo += sky_bounce * (Fibl * (1.0 - rgh * 0.68) + cc * 0.26) * ao * 0.76;

  if (wl > 0.01) {
    vec3 lc_col = mix(vec3(0.68, 0.84, 1.20), vec3(1.20, 0.52, 0.22), step(3.5, u.w_params.x));
    Lo += alb * lc_col * (wl * (0.24 + 0.44 * saturate(N.y)));
  }

  int light_n = min(int(u.fx_params.w + 0.5), 32);
  if (light_n > 0) {
    for (int i = 0; i < 32; ++i) {
      if (i >= light_n) break;
      vec3 to_l = lights[i].pos_radius.xyz - wp;
      float rad = max(lights[i].pos_radius.w, 1.0);
      float d2 = dot(to_l, to_l);
      if (d2 >= rad * rad) continue;
      float d = sqrt(max(d2, 1e-4));
      float fl = saturate(1.0 - d / rad);
      float att = (fl * fl) / (1.0 + 0.028 * d2);
      Lo += eval_pbr_light(N, V, to_l / d, to_linear(lights[i].color_intensity.rgb) * (lights[i].color_intensity.w * att * 2.6), alb, rgh, cc);
    }
  }

  Lo += x_em;
  Lo = apply_aerial_fog(Lo, wp, ce, ca, dist, Ls, sc);
  fragColor = vec4(Lo, 1.0);
}
"#;

pub const FS_TRANSPARENT_BODY: &str = r#"
uniform sampler2D u_noise_tex;

in vec3 v_world_pos;
in vec3 v_local_pos;
in vec3 v_world_normal;
in vec2 v_uv;
in vec4 v_vert_color;
in vec4 v_inst_color;
in vec4 v_material;
in vec4 v_shadow_pos;

out vec4 fragColor;

void main() {
  if (!gl_FrontFacing) discard;
  int did = int(round(v_material.w));
  vec3 N = normalize(v_world_normal);
  vec3 ce = u.camera_pos.xyz;
  vec3 tc = ce - v_world_pos;
  float dist = length(tc);
  vec3 V = tc / max(dist, 1e-4);
  vec3 Ls = normalize(u.sun_dir.xyz);
  vec3 sc = to_linear(u.sun_color.rgb);
  float t = u.sun_color.w;
  float nv = clamp(dot(N, V), 0.0, 1.0);

  if (did == 7) {
    vec3 bc = to_linear(v_vert_color.rgb * v_inst_color.rgb);
    float em = max(v_material.z, 0.0);
    float fade = smoothstep(3.5, 7.8, dist) * (1.0 - smoothstep(24.0, 40.0, dist));
    float a = saturate(v_inst_color.a * fade);
    if (a < 0.01) discard;
    fragColor = vec4(bc * (0.85 + em + u.w_params.z * 0.95), a);
    return;
  }

  if (did == 5) {
    vec3 wp = v_world_pos;
    vec3 wind = vec3(t * 0.022, 0.0, t * 0.011);
    float b1 = tri_samp(u_noise_tex, wp * 0.0022 + wind * 0.25, N, 1.0).r;
    float b2 = tri_samp(u_noise_tex, wp * 0.0065 - wind * 0.35, N, 1.0).b;
    float wisp = b1 * 0.64 + b2 * 0.36;
    float fcore = pow(nv, 1.75);
    float eroded = smoothstep(0.10, 0.86, fcore * 1.12 - (1.0 - wisp) * 0.78);
    float nfade = smoothstep(24.0, 175.0, dist);
    float ffade = 1.0 - smoothstep(4600.0, 10500.0, dist);
    float hthin = mix(0.74, 0.54, smoothstep(1550.0, 3200.0, u.camera_pos.w));
    float alpha = saturate(eroded * v_inst_color.a * hthin * nfade * ffade);
    if (alpha < 0.01) discard;
    float sw = saturate(dot(N, Ls) * 0.48 + 0.62);
    float mie = pow(max(dot(-V, Ls), 0.0), 5.0);
    vec3 bt = to_linear(v_vert_color.rgb * v_inst_color.rgb);
    vec3 col = mix(vec3(0.24, 0.36, 0.56) * bt, (sc * 1.32 + vec3(0.14, 0.16, 0.20)) * bt, smoothstep(0.18, 0.88, sw * (0.72 + 0.44 * wisp)));
    fragColor = vec4(col + sc * mie * (0.45 + 0.55 * (1.0 - nv)), alpha);
    return;
  }

  vec3 bc = to_linear(v_vert_color.rgb * v_inst_color.rgb);
  float fres = pow(max(1.0 - nv, 0.0), 3.6);
  float wave = 0.5 + 0.5 * sin(v_local_pos.y * 0.18 - t * 4.5);
  float grid = smoothstep(0.45, 0.495, abs(fract(v_local_pos.x * 0.06) - 0.5))
             + smoothstep(0.45, 0.495, abs(fract(v_local_pos.z * 0.06) - 0.5));
  float alpha = saturate((0.015 + 0.52 * fres + 0.05 * saturate(grid) * wave) * v_inst_color.a);
  float em = max(v_material.z, 1.5);
  fragColor = vec4(bc * (em * (0.55 + 1.85 * fres + 0.25 * wave)), alpha);
}
"#;

pub const FS_ADDITIVE_BODY: &str = r#"
in vec3 v_world_pos;
in vec3 v_local_pos;
in vec3 v_world_normal;
in vec2 v_uv;
in vec4 v_vert_color;
in vec4 v_inst_color;
in vec4 v_material;
in vec4 v_shadow_pos;

out vec4 fragColor;

void main() {
  vec3 N = normalize(v_world_normal);
  if (!gl_FrontFacing) N = -N;
  vec3 V = normalize(u.camera_pos.xyz - v_world_pos);
  float nv = max(dot(N, V), 0.0);
  vec3 bc = to_linear(v_vert_color.rgb * v_inst_color.rgb);
  float ve = (v_vert_color.a < 0.99) ? (1.0 - v_vert_color.a) * 4.0 : 0.0;
  float em = max(v_material.z + ve, 1.9);
  float core = pow(nv, 2.2);
  float pulse = 0.88 + 0.12 * sin(v_world_pos.y * 0.22 - u.sun_color.w * 8.0);
  fragColor = vec4(mix(bc, vec3(1.0, 0.97, 0.92), core * 0.24) * em * pulse, saturate((0.26 + 0.74 * pow(nv, 0.65)) * v_inst_color.a));
}
"#;

pub const FS_BLOOM_EXTRACT_BODY: &str = r#"
uniform sampler2D u_src_tex;
in vec2 v_uv;
out vec4 fragColor;

void main() {
  vec2 inv = 1.0 / vec2(textureSize(u_src_tex, 0));
  vec3 c0 = texture(u_src_tex, v_uv + vec2(-inv.x, -inv.y)).rgb;
  vec3 c1 = texture(u_src_tex, v_uv + vec2( inv.x, -inv.y)).rgb;
  vec3 c2 = texture(u_src_tex, v_uv + vec2(-inv.x,  inv.y)).rgb;
  vec3 c3 = texture(u_src_tex, v_uv + vec2( inv.x,  inv.y)).rgb;
  float w0 = 1.0 / (1.0 + max(c0.r, max(c0.g, c0.b)));
  float w1 = 1.0 / (1.0 + max(c1.r, max(c1.g, c1.b)));
  float w2 = 1.0 / (1.0 + max(c2.r, max(c2.g, c2.b)));
  float w3 = 1.0 / (1.0 + max(c3.r, max(c3.g, c3.b)));
  vec3 avg = (c0 * w0 + c1 * w1 + c2 * w2 + c3 * w3) / max(w0 + w1 + w2 + w3, 1e-4);
  float luma = dot(avg, vec3(0.2126, 0.7152, 0.0722));
  float soft = clamp(luma - 0.96, 0.0, 0.90);
  soft = (soft * soft) / 1.8001;
  fragColor = vec4(min(avg * (max(soft, luma - 1.41) / max(luma, 1e-4)), vec3(10.0)), 1.0);
}
"#;

pub const FS_BLOOM_DOWN_BODY: &str = r#"
uniform sampler2D u_src_tex;
in vec2 v_uv;
out vec4 fragColor;

void main() {
  vec2 inv = 1.0 / vec2(textureSize(u_src_tex, 0));
  vec3 c = texture(u_src_tex, v_uv).rgb * 0.5;
  c += (texture(u_src_tex, v_uv + vec2(-inv.x, -inv.y)).rgb
      + texture(u_src_tex, v_uv + vec2( inv.x, -inv.y)).rgb
      + texture(u_src_tex, v_uv + vec2(-inv.x,  inv.y)).rgb
      + texture(u_src_tex, v_uv + vec2( inv.x,  inv.y)).rgb) * 0.125;
  fragColor = vec4(c, 1.0);
}
"#;

pub const FS_BLOOM_UP_BODY: &str = r#"
uniform sampler2D u_src_tex;
in vec2 v_uv;
out vec4 fragColor;

void main() {
  vec2 inv = 1.25 / vec2(textureSize(u_src_tex, 0));
  vec3 a = texture(u_src_tex, v_uv).rgb * 4.0;
  a += (texture(u_src_tex, v_uv + vec2(-inv.x, 0.0)).rgb
      + texture(u_src_tex, v_uv + vec2( inv.x, 0.0)).rgb
      + texture(u_src_tex, v_uv + vec2(0.0, -inv.y)).rgb
      + texture(u_src_tex, v_uv + vec2(0.0,  inv.y)).rgb) * 2.0;
  a += texture(u_src_tex, v_uv + vec2(-inv.x, -inv.y)).rgb
     + texture(u_src_tex, v_uv + vec2( inv.x, -inv.y)).rgb
     + texture(u_src_tex, v_uv + vec2(-inv.x,  inv.y)).rgb
     + texture(u_src_tex, v_uv + vec2( inv.x,  inv.y)).rgb;
  fragColor = vec4(a * (1.0 / 16.0), 1.0);
}
"#;

pub const FS_COMPOSITE_BODY: &str = r#"
uniform sampler2D u_hdr_tex;
uniform sampler2D u_bloom_tex;
uniform float u_perf_mode;

in vec2 v_uv;
out vec4 fragColor;

vec3 aces_filmic(vec3 x) {
  return saturate3((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14));
}

void main() {
  vec3 col = texture(u_hdr_tex, v_uv).rgb;
  if (u_perf_mode < 0.5) {
    col += texture(u_bloom_tex, v_uv).rgb * 0.34;
  }
  vec2 ctr = v_uv * 2.0 - 1.0;
  float r = length(ctr);
  vec2 dir = ctr / max(r, 1e-4);
  float t = u.sun_color.w;

  float re = saturate(u.fx_params.x);
  if (re > 0.005) {
    float outer = smoothstep(0.84, 1.42, r);
    float slo = vnoise3(vec3(dir * 5.2, r * 2.0 - t * 5.2));
    float shi = pow(max(vnoise3(vec3(dir * 18.0, r * 1.4 - t * 9.0)), 0.0), 2.4);
    float fil = outer * (0.24 * slo + 1.25 * shi * (0.45 + 0.75 * slo)) * re;
    col += mix(vec3(1.85, 0.26, 0.02), vec3(3.6, 1.65, 0.48), saturate(shi * 1.4)) * fil * 0.95;
  }

  float sf = saturate(u.fx_params.z);
  if (sf > 0.01) {
    float ed = smoothstep(0.68, 1.38, r);
    float rays = pow(max(vnoise3(vec3(dir * 15.0, t * 7.5 - r * 2.4)), 0.0), 3.2);
    col += vec3(0.32, 0.72, 1.20) * ed * rays * sf * 0.62;
    col *= 1.0 - ed * sf * 0.10;
  }

  float wi = u.w_params.y;
  if (wi > 0.05) {
    vec3 wc = weather_fog_col(int(round(u.w_params.x)), u.b_hor.rgb);
    col = mix(col, wc * 0.82, smoothstep(0.76, 1.48, r) * wi * 0.22);
  }
  if (u.w_params.z > 0.01) {
    col += mix(vec3(0.45, 0.60, 0.85), vec3(0.80, 0.35, 0.14), step(3.5, u.w_params.x)) * (u.w_params.z * 0.10);
  }

  col *= 1.0 - smoothstep(0.84, 1.58, r) * 0.18;
  float lm = dot(col, vec3(0.2126, 0.7152, 0.0722));
  col *= mix(vec3(0.95, 0.98, 1.05), vec3(1.04, 1.01, 0.96), smoothstep(0.08, 0.72, lm));

  vec3 mapped = aces_filmic(col * 1.02);
  float ml = dot(mapped, vec3(0.2126, 0.7152, 0.0722));
  mapped = max(mix(vec3(ml), mapped, 1.07), vec3(0.0));
  vec3 srgb = pow(mapped, vec3(1.0 / 2.2));

  float dmg = saturate(u.fx_params.y);
  if (dmg > 0.005) {
    srgb = mix(srgb, vec3(0.95, 0.08, 0.06), saturate(smoothstep(0.35, 1.18, r) * dmg * 0.75));
  }
  fragColor = vec4(saturate3(srgb + (hash21(gl_FragCoord.xy) - 0.5) * (1.5 / 255.0)), 1.0);
}
"#;

pub const VS_HUD_BODY: &str = r#"
layout(location = 0) in vec2 a_corner;
layout(location = 1) in vec4 a_rect;
layout(location = 2) in vec4 a_uv_rect;
layout(location = 3) in vec4 a_color;
layout(location = 4) in vec4 a_params;

out vec2 v_lu;
out vec2 v_ps;
out vec2 v_fu;
out vec4 v_co;
out vec4 v_pr;

void main() {
  vec4 r = a_rect;
  vec4 p = a_params;
  vec2 c = a_corner;
  vec2 px;
  vec2 ps;
  vec2 lu = c;

  if (p.x > 3.5) {
    vec2 d = r.zw - r.xy;
    float l = max(length(d), 1e-3);
    float hw = p.y + 1.25;
    float al = mix(-1.25, l + 1.25, c.x);
    float ac = mix(-hw, hw, c.y);
    vec2 dr = d / l;
    px = r.xy + dr * al + vec2(-dr.y, dr.x) * ac;
    ps = vec2(l, p.y);
    lu = vec2(al, ac);
  } else {
    px = r.xy + c * r.zw;
    ps = r.zw;
  }

  gl_Position = vec4(px.x * u.screen_params.z * 2.0 - 1.0, 1.0 - px.y * u.screen_params.w * 2.0, 0.0, 1.0);
  v_lu = lu;
  v_ps = ps;
  v_fu = mix(a_uv_rect.xy, a_uv_rect.zw, c);
  v_co = a_color;
  v_pr = p;
}
"#;

pub const FS_HUD_BODY: &str = r#"
uniform sampler2D u_font_tex;

in vec2 v_lu;
in vec2 v_ps;
in vec2 v_fu;
in vec4 v_co;
in vec4 v_pr;

out vec4 fragColor;

void main() {
  vec4 p = v_pr;
  vec2 lu = v_lu;
  vec2 s = v_ps;
  int m = int(round(p.x));
  float a = 1.0;
  float e = 0.75;

  if (m == 1) {
    if (texture(u_font_tex, v_fu).r > 0.5) {
      fragColor = v_co;
      return;
    }
    float sh = texture(u_font_tex, v_fu - vec2(1.0 / 128.0, 1.0 / 48.0)).r * step(1.0 / 7.0, lu.y) * p.y * 0.68;
    if (sh > 0.1) {
      fragColor = vec4(0.01, 0.02, 0.04, sh * v_co.a);
      return;
    }
    discard;
  } else if (m == 0) {
    vec2 hs = s * 0.5;
    float r = min(p.y, min(hs.x, hs.y));
    vec2 q = abs((lu - 0.5) * s) - (hs - r);
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
    a = 1.0 - smoothstep(-e, e, d);
    if (p.z > 0.5) {
      a = clamp(a - (1.0 - smoothstep(-e, e, d + p.z)), 0.0, 1.0);
    }
  } else if (m == 2 || m == 3) {
    float rad = min(s.x, s.y) * 0.5;
    vec2 v = (lu - 0.5) * 2.0;
    float d = (m == 2) ? length(v) : (abs(v.x) + abs(v.y));
    float aa = max(((m == 2) ? 1.5 : 2.0) / max(rad, 1.0), (m == 2) ? 0.02 : 0.03);
    a = 1.0 - smoothstep(1.0 - aa, 1.0 + aa, d);
    if (p.y > 1e-3) {
      a *= smoothstep(p.y - aa, p.y + aa, d);
    }
    if (p.z > 1e-3 && p.z < 0.999) {
      float pi = 3.1415927;
      float hs = p.z * pi;
      vec2 av = (dot(v, v) > 1e-8) ? v : vec2(0.0, -1.0);
      float df = atan(av.x, -av.y) - (p.w + hs);
      df -= 2.0 * pi * floor((df + pi) / (2.0 * pi));
      a *= 1.0 - smoothstep(-e, e, (abs(df) - hs) * max(d * rad, 1.0));
    }
  } else {
    a = 1.0 - smoothstep(s.y - e, s.y + e, length(vec2(lu.x - clamp(lu.x, 0.0, s.x), lu.y)));
  }

  vec4 out_col = v_co;
  out_col.a *= a;
  if (out_col.a < 5e-3) discard;
  fragColor = out_col;
}
"#;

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
    perf_loc_opaque: gl::GLint,
    perf_loc_grass: gl::GLint,
    perf_loc_transparent: gl::GLint,
    perf_loc_additive: gl::GLint,
    perf_loc_composite: gl::GLint,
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

    // Programs
    programs: GlPrograms,

    // Shared UBOs
    uniform_ubo: gl::GLuint,
    lights_ubo: gl::GLuint,

    // Fullscreen triangle VAO/VBO
    fs_vao: gl::GLuint,
    fs_vbo: gl::GLuint,

    // HUD instanced quad VAO + static corner VBO + dynamic HudQuad VBO
    hud_vao: gl::GLuint,
    hud_corner_vbo: gl::GLuint,
    hud_inst_vbo: gl::GLuint,
    hud_inst_cap: usize,

    // Per-pass dynamic instance VBOs
    pass_vbos: [gl::GLuint; 5],
    pass_caps: [usize; 5],

    // 48 procedural meshes (0..44 MeshId + 44..48 grass)
    meshes: Vec<GlMesh>,

    // Procedural PBR & font textures
    noise_tex: gl::GLuint,
    detail_tex: gl::GLuint,
    ground_tex: gl::GLuint,
    font_tex: gl::GLuint,

    // Shadow depth target
    shadow_tex: gl::GLuint,
    shadow_fbo: gl::GLuint,

    // Size-dependent HDR + 3-level Kawase bloom targets
    hdr_tex: gl::GLuint,
    depth_rb: gl::GLuint,
    hdr_fbo: gl::GLuint,
    bloom_tex: [gl::GLuint; 3],
    bloom_fbo: [gl::GLuint; 3],
    bloom_sizes: [(i32, i32); 3],
}

#[cfg(target_os = "android")]
impl Gles3Renderer {
    /// Creates an uninitialized renderer state (`perf_mode = true` by default on Android).
    /// Call [`Self::on_surface_created`] once an OpenGL ES 3.0 EGL context is current.
    pub fn new(width: u32, height: u32) -> Self {
        let perf_mode = true;
        Self {
            width: width.max(1) as i32,
            height: height.max(1) as i32,
            perf_mode,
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
            // Shared UBOs (GL_STREAM_DRAW for zero-stall per-frame buffer orphaning)
            gl::glGenBuffers(1, &mut self.uniform_ubo);
            gl::glBindBuffer(gl::GL_UNIFORM_BUFFER, self.uniform_ubo);
            gl::glBufferData(
                gl::GL_UNIFORM_BUFFER,
                UNIFORMS_BYTES as gl::GLsizeiptr,
                ptr::null(),
                gl::GL_STREAM_DRAW,
            );
            gl::glBindBufferBase(gl::GL_UNIFORM_BUFFER, 0, self.uniform_ubo);

            gl::glGenBuffers(1, &mut self.lights_ubo);
            gl::glBindBuffer(gl::GL_UNIFORM_BUFFER, self.lights_ubo);
            gl::glBufferData(
                gl::GL_UNIFORM_BUFFER,
                LIGHTS_BYTES as gl::GLsizeiptr,
                ptr::null(),
                gl::GL_STREAM_DRAW,
            );
            gl::glBindBufferBase(gl::GL_UNIFORM_BUFFER, 1, self.lights_ubo);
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
            gl::glBindVertexArray(0);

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

            // Per-pass dynamic instance VBOs
            gl::glGenBuffers(5, self.pass_vbos.as_mut_ptr());
            self.pass_caps = [0; 5];
        }

        // Upload procedural PBR textures + font atlas
        self.upload_textures();

        // Upload all 48 procedural meshes
        self.upload_all_meshes(meshes);

        // Shadow & size-dependent HDR/bloom render targets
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
            gl::glEnableVertexAttribArray(0);
            gl::glVertexAttribPointer(0, 3, gl::GL_FLOAT, gl::GL_FALSE, stride, ptr::null());
            gl::glEnableVertexAttribArray(1);
            gl::glVertexAttribPointer(1, 3, gl::GL_FLOAT, gl::GL_FALSE, stride, 12 as *const _);
            gl::glEnableVertexAttribArray(2);
            gl::glVertexAttribPointer(2, 2, gl::GL_FLOAT, gl::GL_FALSE, stride, 24 as *const _);
            gl::glEnableVertexAttribArray(3);
            gl::glVertexAttribPointer(3, 4, gl::GL_FLOAT, gl::GL_FALSE, stride, 32 as *const _);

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
            gl::glBindBuffer(gl::GL_UNIFORM_BUFFER, self.uniform_ubo);
            gl::glBufferData(
                gl::GL_UNIFORM_BUFFER,
                UNIFORMS_BYTES as gl::GLsizeiptr,
                ptr::null(),
                gl::GL_STREAM_DRAW,
            );
            gl::glBufferSubData(
                gl::GL_UNIFORM_BUFFER,
                0,
                UNIFORMS_BYTES as gl::GLsizeiptr,
                ptr::from_ref(frame.uniforms).cast(),
            );

            if !frame.lights.is_empty() {
                let count = frame.lights.len().min(32);
                gl::glBindBuffer(gl::GL_UNIFORM_BUFFER, self.lights_ubo);
                gl::glBufferData(
                    gl::GL_UNIFORM_BUFFER,
                    LIGHTS_BYTES as gl::GLsizeiptr,
                    ptr::null(),
                    gl::GL_STREAM_DRAW,
                );
                gl::glBufferSubData(
                    gl::GL_UNIFORM_BUFFER,
                    0,
                    (count * size_of::<PointLight>()) as gl::GLsizeiptr,
                    frame.lights.as_ptr().cast(),
                );
            }
            gl::glBindBuffer(gl::GL_UNIFORM_BUFFER, 0);
        }

        // Upload per-pass instance arrays up front
        let shadow_slice = if shadow_fade > 0.01 && frame.shadow_range.1 > 0 {
            &frame.staged_instances
                [frame.shadow_range.0..frame.shadow_range.0 + frame.shadow_range.1]
        } else {
            &[]
        };
        let opaque_slice = if frame.opaque_range.1 > 0 {
            &frame.staged_instances
                [frame.opaque_range.0..frame.opaque_range.0 + frame.opaque_range.1]
        } else {
            &[]
        };
        let transparent_slice = if frame.transparent_range.1 > 0 {
            &frame.staged_instances
                [frame.transparent_range.0..frame.transparent_range.0 + frame.transparent_range.1]
        } else {
            &[]
        };
        let additive_slice = if frame.additive_range.1 > 0 {
            &frame.staged_instances
                [frame.additive_range.0..frame.additive_range.0 + frame.additive_range.1]
        } else {
            &[]
        };

        let shadow_count = self.upload_pass_instances(PASS_SHADOW, shadow_slice);
        let opaque_count = self.upload_pass_instances(PASS_OPAQUE, opaque_slice);
        let grass_count = self.upload_pass_instances_raw(
            PASS_GRASS,
            frame.grass_instances.as_ptr().cast(),
            frame.grass_instances.len(),
        );
        let transparent_count = self.upload_pass_instances(PASS_TRANSPARENT, transparent_slice);
        let additive_count = self.upload_pass_instances(PASS_ADDITIVE, additive_slice);
        let total_instances =
            (opaque_count + grass_count + transparent_count + additive_count) as u32;

        // Prevent texture/FBO feedback hazards before shadow pass
        self.unbind_sampler_units();

        unsafe {
            // ----------------------------------------------------------------
            // Pass 1: Directional Shadow Map (2048 HIGH / 1024 PERF DEPTH_COMPONENT24)
            // ----------------------------------------------------------------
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

            // ----------------------------------------------------------------
            // Pass 2: Main HDR Offscreen Scene (Opaque -> Grass -> Sky @ z=1.0 -> Transparent -> Additive)
            // ----------------------------------------------------------------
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
                gl::glActiveTexture(gl::GL_TEXTURE0);
                gl::glBindTexture(gl::GL_TEXTURE_2D, self.shadow_tex);
                gl::glActiveTexture(gl::GL_TEXTURE0 + 1);
                gl::glBindTexture(gl::GL_TEXTURE_2D, self.noise_tex);
                gl::glActiveTexture(gl::GL_TEXTURE0 + 2);
                gl::glBindTexture(gl::GL_TEXTURE_2D, self.detail_tex);
                gl::glActiveTexture(gl::GL_TEXTURE0 + 3);
                gl::glBindTexture(gl::GL_TEXTURE_2D, self.ground_tex);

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

            // Mobile TBDR optimization: discard hdr_fbo depth attachment (never read after Pass 2;
            // avoids flushing 24-bit depth buffer out to LPDDR RAM!).
            let depth_att = gl::GL_DEPTH_ATTACHMENT;
            gl::glInvalidateFramebuffer(gl::GL_FRAMEBUFFER, 1, &depth_att);

            // ----------------------------------------------------------------
            // Pass 3: 3-Level Kawase HDR Bloom Pyramid (bypassed in PERF mode)
            // ----------------------------------------------------------------
            self.unbind_sampler_units();
            gl::glDisable(gl::GL_DEPTH_TEST);
            gl::glDepthMask(gl::GL_FALSE);
            gl::glBindVertexArray(self.fs_vao);

            if !self.perf_mode {
                // Extract HDR -> bloom_0
                gl::glDisable(gl::GL_BLEND);
                gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, self.bloom_fbo[0]);
                gl::glViewport(0, 0, self.bloom_sizes[0].0, self.bloom_sizes[0].1);
                gl::glUseProgram(self.programs.bloom_extract);
                gl::glActiveTexture(gl::GL_TEXTURE0);
                gl::glBindTexture(gl::GL_TEXTURE_2D, self.hdr_tex);
                gl::glDrawArrays(gl::GL_TRIANGLES, 0, 3);
                draw_calls += 1;

                // Downsample bloom_0 -> bloom_1
                gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, self.bloom_fbo[1]);
                gl::glViewport(0, 0, self.bloom_sizes[1].0, self.bloom_sizes[1].1);
                gl::glUseProgram(self.programs.bloom_down);
                gl::glBindTexture(gl::GL_TEXTURE_2D, self.bloom_tex[0]);
                gl::glDrawArrays(gl::GL_TRIANGLES, 0, 3);
                draw_calls += 1;

                // Downsample bloom_1 -> bloom_2
                gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, self.bloom_fbo[2]);
                gl::glViewport(0, 0, self.bloom_sizes[2].0, self.bloom_sizes[2].1);
                gl::glBindTexture(gl::GL_TEXTURE_2D, self.bloom_tex[1]);
                gl::glDrawArrays(gl::GL_TRIANGLES, 0, 3);
                draw_calls += 1;

                // Additive Upsample bloom_2 -> bloom_1
                gl::glEnable(gl::GL_BLEND);
                gl::glBlendEquation(gl::GL_FUNC_ADD);
                gl::glBlendFuncSeparate(gl::GL_ONE, gl::GL_ONE, gl::GL_ONE, gl::GL_ONE);
                gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, self.bloom_fbo[1]);
                gl::glViewport(0, 0, self.bloom_sizes[1].0, self.bloom_sizes[1].1);
                gl::glUseProgram(self.programs.bloom_up);
                gl::glBindTexture(gl::GL_TEXTURE_2D, self.bloom_tex[2]);
                gl::glDrawArrays(gl::GL_TRIANGLES, 0, 3);
                draw_calls += 1;

                // Additive Upsample bloom_1 -> bloom_0
                gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, self.bloom_fbo[0]);
                gl::glViewport(0, 0, self.bloom_sizes[0].0, self.bloom_sizes[0].1);
                gl::glBindTexture(gl::GL_TEXTURE_2D, self.bloom_tex[1]);
                gl::glDrawArrays(gl::GL_TRIANGLES, 0, 3);
                draw_calls += 1;
            }

            // ----------------------------------------------------------------
            // Pass 4: ACES Filmic Composite -> Default Framebuffer (0)
            // ----------------------------------------------------------------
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

            // ----------------------------------------------------------------
            // Pass 5: Single-Draw-Call Instanced 2D Tactical GPU HUD
            // (kept in the same unbroken FBO 0 TBDR render pass as Pass 4 Composite)
            // ----------------------------------------------------------------
            if !frame.hud_quads.is_empty() {
                let hud_bytes = frame.hud_quads.len() * HUD_QUAD_STRIDE;
                gl::glBindBuffer(gl::GL_ARRAY_BUFFER, self.hud_inst_vbo);
                if hud_bytes > self.hud_inst_cap {
                    self.hud_inst_cap = hud_bytes.max(2048 * HUD_QUAD_STRIDE);
                }
                // Orphan before upload to avoid implicit GPU pipeline sync stalls.
                gl::glBufferData(
                    gl::GL_ARRAY_BUFFER,
                    self.hud_inst_cap as gl::GLsizeiptr,
                    ptr::null(),
                    gl::GL_STREAM_DRAW,
                );
                gl::glBufferSubData(
                    gl::GL_ARRAY_BUFFER,
                    0,
                    hud_bytes as gl::GLsizeiptr,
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
            // Pass 4 + Pass 5 finish on FBO 0 so the default render pass is never split
            // (never invalidate shadow_fbo or default FBO 0!).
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
        let pairs = [
            (self.programs.opaque, self.programs.perf_loc_opaque),
            (self.programs.grass, self.programs.perf_loc_grass),
            (
                self.programs.transparent,
                self.programs.perf_loc_transparent,
            ),
            (self.programs.additive, self.programs.perf_loc_additive),
            (self.programs.composite, self.programs.perf_loc_composite),
        ];
        unsafe {
            for (prog, loc) in pairs {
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
                gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_WRAP_S, gl::GL_REPEAT);
                gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_WRAP_T, gl::GL_REPEAT);
                gl::glTexParameteri(
                    gl::GL_TEXTURE_2D,
                    gl::GL_TEXTURE_MIN_FILTER,
                    gl::GL_LINEAR_MIPMAP_LINEAR,
                );
                gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_MAG_FILTER, gl::GL_LINEAR);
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
            gl::glTexParameteri(
                gl::GL_TEXTURE_2D,
                gl::GL_TEXTURE_WRAP_S,
                gl::GL_CLAMP_TO_EDGE,
            );
            gl::glTexParameteri(
                gl::GL_TEXTURE_2D,
                gl::GL_TEXTURE_WRAP_T,
                gl::GL_CLAMP_TO_EDGE,
            );
            gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_MIN_FILTER, gl::GL_NEAREST);
            gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_MAG_FILTER, gl::GL_NEAREST);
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
            gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_MIN_FILTER, gl::GL_LINEAR);
            gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_MAG_FILTER, gl::GL_LINEAR);
            gl::glTexParameteri(
                gl::GL_TEXTURE_2D,
                gl::GL_TEXTURE_WRAP_S,
                gl::GL_CLAMP_TO_EDGE,
            );
            gl::glTexParameteri(
                gl::GL_TEXTURE_2D,
                gl::GL_TEXTURE_WRAP_T,
                gl::GL_CLAMP_TO_EDGE,
            );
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
            gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_MIN_FILTER, gl::GL_LINEAR);
            gl::glTexParameteri(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_MAG_FILTER, gl::GL_LINEAR);
            gl::glTexParameteri(
                gl::GL_TEXTURE_2D,
                gl::GL_TEXTURE_WRAP_S,
                gl::GL_CLAMP_TO_EDGE,
            );
            gl::glTexParameteri(
                gl::GL_TEXTURE_2D,
                gl::GL_TEXTURE_WRAP_T,
                gl::GL_CLAMP_TO_EDGE,
            );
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
        unsafe {
            gl::glBindBuffer(gl::GL_ARRAY_BUFFER, self.pass_vbos[pass]);
            if bytes > self.pass_caps[pass] {
                self.pass_caps[pass] = bytes.max(4096 * INSTANCE_STRIDE);
            }
            // Orphan dynamic instance VBO before writing to eliminate implicit CPU-GPU stalls.
            gl::glBufferData(
                gl::GL_ARRAY_BUFFER,
                self.pass_caps[pass] as gl::GLsizeiptr,
                ptr::null(),
                gl::GL_STREAM_DRAW,
            );
            gl::glBufferSubData(gl::GL_ARRAY_BUFFER, 0, bytes as gl::GLsizeiptr, ptr);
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
                let stride = INSTANCE_STRIDE as gl::GLsizei;
                gl::glBindVertexArray(mesh.vao);
                gl::glVertexAttribPointer(
                    4,
                    4,
                    gl::GL_FLOAT,
                    gl::GL_FALSE,
                    stride,
                    base_byte as *const _,
                );
                gl::glVertexAttribPointer(
                    5,
                    4,
                    gl::GL_FLOAT,
                    gl::GL_FALSE,
                    stride,
                    (base_byte + 16) as *const _,
                );
                gl::glVertexAttribPointer(
                    6,
                    4,
                    gl::GL_FLOAT,
                    gl::GL_FALSE,
                    stride,
                    (base_byte + 32) as *const _,
                );
                gl::glVertexAttribPointer(
                    7,
                    4,
                    gl::GL_FLOAT,
                    gl::GL_FALSE,
                    stride,
                    (base_byte + 48) as *const _,
                );
                gl::glVertexAttribPointer(
                    8,
                    4,
                    gl::GL_FLOAT,
                    gl::GL_FALSE,
                    stride,
                    (base_byte + 64) as *const _,
                );
                gl::glVertexAttribPointer(
                    9,
                    4,
                    gl::GL_FLOAT,
                    gl::GL_FALSE,
                    stride,
                    (base_byte + 80) as *const _,
                );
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
    let mut ptrs = [ptr::null::<c_char>(); 6];
    let mut lens = [0 as gl::GLint; 6];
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
fn link_program(vs_parts: &[&str], fs_parts: &[&str], label: &str) -> Result<gl::GLuint, String> {
    let vs = compile_shader(gl::GL_VERTEX_SHADER, vs_parts, label)?;
    let fs = match compile_shader(gl::GL_FRAGMENT_SHADER, fs_parts, label) {
        Ok(s) => s,
        Err(e) => {
            unsafe { gl::glDeleteShader(vs) };
            return Err(e);
        }
    };
    let prog = unsafe { gl::glCreateProgram() };
    if prog == 0 {
        unsafe {
            gl::glDeleteShader(vs);
            gl::glDeleteShader(fs);
        }
        return Err(format!("GLES3 glCreateProgram failed for {label}"));
    }
    unsafe {
        gl::glAttachShader(prog, vs);
        gl::glAttachShader(prog, fs);
        gl::glLinkProgram(prog);
        gl::glDeleteShader(vs);
        gl::glDeleteShader(fs);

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
fn set_sampler_uniform(prog: gl::GLuint, name: &CStr, unit: gl::GLint) {
    unsafe {
        let loc = gl::glGetUniformLocation(prog, name.as_ptr());
        if loc >= 0 {
            gl::glUniform1i(loc, unit);
        }
    }
}

#[cfg(target_os = "android")]
fn build_programs() -> Result<GlPrograms, String> {
    let shadow = link_program(
        &[GLSL_HEADER, GLSL_UNIFORMS_BLOCK, VS_SHADOW_BODY],
        &[GLSL_HEADER, FS_SHADOW_BODY],
        "shadow",
    )?;
    let sky = link_program(
        &[GLSL_HEADER, VS_SKY_BODY],
        &[
            GLSL_HEADER,
            GLSL_UNIFORMS_BLOCK,
            GLSL_COMMON_HELPERS,
            FS_SKY_BODY,
        ],
        "sky",
    )?;
    let opaque = link_program(
        &[GLSL_HEADER, GLSL_UNIFORMS_BLOCK, VS_SCENE_BODY],
        &[
            GLSL_HEADER,
            GLSL_UNIFORMS_BLOCK,
            FS_OPAQUE_DECLS,
            GLSL_COMMON_HELPERS,
            FS_OPAQUE_BODY,
        ],
        "opaque",
    )?;
    let grass = link_program(
        &[GLSL_HEADER, GLSL_UNIFORMS_BLOCK, VS_SCENE_BODY],
        &[
            GLSL_HEADER,
            GLSL_UNIFORMS_BLOCK,
            FS_OPAQUE_DECLS,
            GLSL_COMMON_HELPERS,
            FS_GRASS_BODY,
        ],
        "grass",
    )?;
    let transparent = link_program(
        &[GLSL_HEADER, GLSL_UNIFORMS_BLOCK, VS_SCENE_BODY],
        &[
            GLSL_HEADER,
            GLSL_UNIFORMS_BLOCK,
            GLSL_COMMON_HELPERS,
            FS_TRANSPARENT_BODY,
        ],
        "transparent",
    )?;
    let additive = link_program(
        &[GLSL_HEADER, GLSL_UNIFORMS_BLOCK, VS_SCENE_BODY],
        &[
            GLSL_HEADER,
            GLSL_UNIFORMS_BLOCK,
            GLSL_COMMON_HELPERS,
            FS_ADDITIVE_BODY,
        ],
        "additive",
    )?;
    let bloom_extract = link_program(
        &[GLSL_HEADER, VS_FULLSCREEN_BODY],
        &[GLSL_HEADER, FS_BLOOM_EXTRACT_BODY],
        "bloom_extract",
    )?;
    let bloom_down = link_program(
        &[GLSL_HEADER, VS_FULLSCREEN_BODY],
        &[GLSL_HEADER, FS_BLOOM_DOWN_BODY],
        "bloom_down",
    )?;
    let bloom_up = link_program(
        &[GLSL_HEADER, VS_FULLSCREEN_BODY],
        &[GLSL_HEADER, FS_BLOOM_UP_BODY],
        "bloom_up",
    )?;
    let composite = link_program(
        &[GLSL_HEADER, VS_FULLSCREEN_BODY],
        &[
            GLSL_HEADER,
            GLSL_UNIFORMS_BLOCK,
            GLSL_COMMON_HELPERS,
            FS_COMPOSITE_BODY,
        ],
        "composite",
    )?;
    let hud = link_program(
        &[GLSL_HEADER, GLSL_UNIFORMS_BLOCK, VS_HUD_BODY],
        &[GLSL_HEADER, FS_HUD_BODY],
        "hud",
    )?;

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
    bind_uniform_block(opaque, c"PointLights", 1);
    bind_uniform_block(grass, c"PointLights", 1);

    unsafe {
        gl::glUseProgram(sky);
        set_sampler_uniform(sky, c"u_noise_tex", 0);
        set_sampler_uniform(sky, c"u_detail_tex", 1);

        gl::glUseProgram(opaque);
        set_sampler_uniform(opaque, c"u_shadow_tex", 0);
        set_sampler_uniform(opaque, c"u_noise_tex", 1);
        set_sampler_uniform(opaque, c"u_detail_tex", 2);
        set_sampler_uniform(opaque, c"u_ground_tex", 3);

        gl::glUseProgram(grass);
        set_sampler_uniform(grass, c"u_shadow_tex", 0);
        set_sampler_uniform(grass, c"u_noise_tex", 1);
        set_sampler_uniform(grass, c"u_ground_tex", 3);

        gl::glUseProgram(transparent);
        set_sampler_uniform(transparent, c"u_noise_tex", 0);

        gl::glUseProgram(bloom_extract);
        set_sampler_uniform(bloom_extract, c"u_src_tex", 0);

        gl::glUseProgram(bloom_down);
        set_sampler_uniform(bloom_down, c"u_src_tex", 0);

        gl::glUseProgram(bloom_up);
        set_sampler_uniform(bloom_up, c"u_src_tex", 0);

        gl::glUseProgram(composite);
        set_sampler_uniform(composite, c"u_hdr_tex", 0);
        set_sampler_uniform(composite, c"u_bloom_tex", 1);

        gl::glUseProgram(hud);
        set_sampler_uniform(hud, c"u_font_tex", 0);

        let perf_loc_opaque = gl::glGetUniformLocation(opaque, c"u_perf_mode".as_ptr());
        let perf_loc_grass = gl::glGetUniformLocation(grass, c"u_perf_mode".as_ptr());
        let perf_loc_transparent = gl::glGetUniformLocation(transparent, c"u_perf_mode".as_ptr());
        let perf_loc_additive = gl::glGetUniformLocation(additive, c"u_perf_mode".as_ptr());
        let perf_loc_composite = gl::glGetUniformLocation(composite, c"u_perf_mode".as_ptr());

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
            perf_loc_opaque,
            perf_loc_grass,
            perf_loc_transparent,
            perf_loc_additive,
            perf_loc_composite,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn gles3_shaders_are_valid_es300_with_required_bindings_and_materials() {
        assert!(GLSL_HEADER.starts_with("#version 300 es\n"));
        assert!(GLSL_HEADER.contains("precision highp sampler2D;"));
        assert!(GLSL_UNIFORMS_BLOCK.contains("uniform FrameUniforms"));
        assert!(GLSL_UNIFORMS_BLOCK.contains("vec4 grass_pushers[4];"));

        let stages = [
            ("vs_shadow", VS_SHADOW_BODY),
            ("fs_shadow", FS_SHADOW_BODY),
            ("vs_fullscreen", VS_FULLSCREEN_BODY),
            ("vs_sky", VS_SKY_BODY),
            ("fs_sky", FS_SKY_BODY),
            ("vs_scene", VS_SCENE_BODY),
            ("fs_opaque", FS_OPAQUE_BODY),
            ("fs_grass", FS_GRASS_BODY),
            ("fs_transparent", FS_TRANSPARENT_BODY),
            ("fs_additive", FS_ADDITIVE_BODY),
            ("fs_bloom_extract", FS_BLOOM_EXTRACT_BODY),
            ("fs_bloom_down", FS_BLOOM_DOWN_BODY),
            ("fs_bloom_up", FS_BLOOM_UP_BODY),
            ("fs_composite", FS_COMPOSITE_BODY),
            ("vs_hud", VS_HUD_BODY),
            ("fs_hud", FS_HUD_BODY),
        ];
        for (name, body) in stages {
            assert!(
                body.contains("void main()"),
                "shader {name} missing void main()"
            );
            assert!(
                !body.contains("#version"),
                "shader body {name} should not duplicate #version header"
            );
        }

        // Verify FS_OPAQUE is 100% discard-free (enables full Hardware Early-Z on mobile GPUs!)
        assert!(
            !FS_OPAQUE_BODY.contains("discard"),
            "FS_OPAQUE_BODY must be discard-free for Hardware Early-Z"
        );
        assert!(
            !FS_OPAQUE_BODY.contains("did == 16"),
            "grass shading must live in dedicated FS_GRASS_BODY"
        );
        // Verify dedicated lean FS_GRASS handles IGN dither discard + shadow PCF + point-light guard
        assert!(FS_GRASS_BODY.contains("discard"));
        assert!(FS_GRASS_BODY.contains("sample_shadow_pcf"));
        assert!(FS_GRASS_BODY.contains("dot(N, Ls) <= 0.001"));
        assert!(FS_GRASS_BODY.contains("if (light_n > 0)"));
        // Verify Sky vertex shader renders at far plane depth = 1.0 (NDC z = +1.0)
        assert!(
            VS_SKY_BODY.contains("1.0, 1.0"),
            "VS_SKY_BODY must place sky dome at NDC z = 1.0 for Early-Z rejection"
        );

        // Verify all 15 solid PBR detail IDs + back-lit shadow early-out + point-light guard
        assert!(FS_OPAQUE_DECLS.contains("uniform PointLights"));
        assert!(FS_OPAQUE_DECLS.contains("sampler2DShadow u_shadow_tex"));
        assert!(FS_OPAQUE_DECLS.contains("uniform float u_perf_mode;"));
        assert!(VS_SCENE_BODY.contains("uniform float u_perf_mode;"));
        assert!(FS_COMPOSITE_BODY.contains("uniform float u_perf_mode;"));
        for did in [0, 1, 2, 3, 4, 6, 8, 9, 10, 11, 12, 13, 14, 15] {
            let needle = format!("did == {did}");
            assert!(
                FS_OPAQUE_BODY.contains(&needle),
                "FS_OPAQUE_BODY missing material branch {needle}"
            );
        }
        assert!(FS_OPAQUE_BODY.contains("sample_shadow_pcf"));
        assert!(FS_OPAQUE_BODY.contains("dot(N, Ls) <= 0.001"));
        assert!(FS_OPAQUE_BODY.contains("if (light_n > 0)"));
        assert!(FS_COMPOSITE_BODY.contains("aces_filmic"));
        assert!(FS_HUD_BODY.contains("u_font_tex"));

        // Verify TBDR glInvalidateFramebuffer FFI symbol is declared and invoked
        let src = include_str!("gles3.rs");
        assert!(src.contains("pub fn glInvalidateFramebuffer("));
        assert!(src.contains("gl::glInvalidateFramebuffer("));
    }
}
