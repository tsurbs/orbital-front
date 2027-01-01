// ORBITAL FRONT — Pure Static WebGL2 HDR Renderer (GLSL ES 3.00)
// Faithful 1:1 port of src/render/shaders.rs & src/render/gles3.rs.
// Zero dependencies, zero per-frame JS allocations (auto-invalidated WASM view cache).

const SHADOW_SIZE_HIGH = 2048;
const SHADOW_SIZE_PERF = 1024;
const VERTEX_STRIDE = 48;    // 12 f32: pos3, norm3, uv2, col4
const INSTANCE_STRIDE = 96;  // 24 f32: mat4 model (16) + color (4) + material (4)
const HUD_QUAD_STRIDE = 64;  // 16 f32: rect (4) + uv_rect (4) + color (4) + params (4)
const UNIFORMS_BYTES = 416;  // 104 f32 (std140 FrameUniforms)
const LIGHTS_BYTES = 1024;   // 32 * 32 bytes (std140 PointLights)

const PASS_SHADOW = 0;
const PASS_OPAQUE = 1;
const PASS_ADDITIVE = 2;
const PASS_GRASS = 3;
const PASS_TRANSPARENT = 4;

// Strictly verified watertight CCW solid meshes safe for GL_CULL_FACE (matches frame_pack.rs).
const CULL_MASK_LO = (1 << 3) | (1 << 11) | (1 << 14) | (1 << 18) | (1 << 19) | (1 << 20) | (1 << 23);
const CULL_MASK_HI = (1 << (32 - 32)) | (1 << (34 - 32)) | (1 << (35 - 32)) | (1 << (40 - 32)) | (1 << (43 - 32));
function isMeshBackfaceCullable(meshId) {
  if (meshId < 32) return ((CULL_MASK_LO >>> meshId) & 1) !== 0;
  if (meshId < 64) return ((CULL_MASK_HI >>> (meshId - 32)) & 1) !== 0;
  return false;
}

const GLSL_HEADER = `#version 300 es
precision highp float;
precision highp int;
`;

const GLSL_UNIFORMS_BLOCK = `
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
`;

const GLSL_COMMON_HELPERS = `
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

float noise3(vec3 p) {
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
`;

// ============================================================================
// 1. Shadow Pass Shaders
// ============================================================================
const VS_SHADOW = `${GLSL_HEADER}${GLSL_UNIFORMS_BLOCK}
layout(location = 0) in vec3 a_pos;
layout(location = 4) in vec4 a_m0;
layout(location = 5) in vec4 a_m1;
layout(location = 6) in vec4 a_m2;
layout(location = 7) in vec4 a_m3;

void main() {
  mat4 model = mat4(a_m0, a_m1, a_m2, a_m3);
  gl_Position = u.shadow_vp * (model * vec4(a_pos, 1.0));
}
`;

const FS_SHADOW = `${GLSL_HEADER}
void main() {}
`;

// ============================================================================
// 2. Fullscreen Triangle & Sky Dome Vertex Shaders (Bottom-up UV matching WebGL2 FBOs)
// ============================================================================
const VS_FULLSCREEN = `${GLSL_HEADER}
layout(location = 0) in vec2 a_pos;
out vec2 v_uv;

void main() {
  v_uv = a_pos * 0.5 + 0.5;
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
`;

// Sky Dome drawn LAST at NDC z = +1.0 (depth = 1.0, LEQUAL) so Hardware Early-Z skips ~70% occluded pixels.
const VS_SKY = `${GLSL_HEADER}
layout(location = 0) in vec2 a_pos;
out vec2 v_uv;

void main() {
  v_uv = a_pos * 0.5 + 0.5;
  gl_Position = vec4(a_pos, 1.0, 1.0);
}
`;

// ============================================================================
// 3. Procedural Sky Dome + Space Starfield + Nebula + Weather
// ============================================================================
const FS_SKY = `${GLSL_HEADER}${GLSL_UNIFORMS_BLOCK}${GLSL_COMMON_HELPERS}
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
`;

// ============================================================================
// 4. Scene Vertex Shader (Opaque + Grass Wind/Pushers + Transparent + Additive)
// ============================================================================
const VS_SCENE = `${GLSL_HEADER}${GLSL_UNIFORMS_BLOCK}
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
`;

// ============================================================================
// 5. Full 16-Material Cook-Torrance PBR + 12-Tap Vogel PCF Shadow Fragment Shader
// ============================================================================
const FS_OPAQUE = `${GLSL_HEADER}${GLSL_UNIFORMS_BLOCK}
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

${GLSL_COMMON_HELPERS}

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
`;

// ============================================================================
// 5b. Dedicated Lean Grass Fragment Shader (isolates IGN discard for Early-Z on FS_OPAQUE)
// ============================================================================
const FS_GRASS = `${GLSL_HEADER}${GLSL_UNIFORMS_BLOCK}
struct PointLight {
  vec4 pos_radius;
  vec4 color_intensity;
};
layout(std140) uniform PointLights {
  PointLight lights[32];
};

uniform highp sampler2DShadow u_shadow_tex;
uniform sampler2D u_noise_tex;
uniform sampler2D u_ground_tex;
uniform float u_perf_mode;

${GLSL_COMMON_HELPERS}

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
`;

// ============================================================================
// 6. Transparent Fragment Shader (Clouds, Dome Shields, Weather Particles)
// ============================================================================
const FS_TRANSPARENT = `${GLSL_HEADER}${GLSL_UNIFORMS_BLOCK}${GLSL_COMMON_HELPERS}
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
`;

// ============================================================================
// 7. Additive HDR Glow Fragment Shader (Blaster Bolts, Plumes, Explosions)
// ============================================================================
const FS_ADDITIVE = `${GLSL_HEADER}${GLSL_UNIFORMS_BLOCK}${GLSL_COMMON_HELPERS}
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
`;

// ============================================================================
// 8. 3-Level Kawase HDR Bloom & ACES Filmic Composite Fragment Shaders
// ============================================================================
const FS_BLOOM_EXTRACT = `${GLSL_HEADER}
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
`;

const FS_BLOOM_DOWN = `${GLSL_HEADER}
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
`;

const FS_BLOOM_UP = `${GLSL_HEADER}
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
`;

const FS_COMPOSITE = `${GLSL_HEADER}${GLSL_UNIFORMS_BLOCK}${GLSL_COMMON_HELPERS}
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
    float slo = noise3(vec3(dir * 5.2, r * 2.0 - t * 5.2));
    float shi = pow(max(noise3(vec3(dir * 18.0, r * 1.4 - t * 9.0)), 0.0), 2.4);
    float fil = outer * (0.24 * slo + 1.25 * shi * (0.45 + 0.75 * slo)) * re;
    col += mix(vec3(1.85, 0.26, 0.02), vec3(3.6, 1.65, 0.48), saturate(shi * 1.4)) * fil * 0.95;
  }

  float sf = saturate(u.fx_params.z);
  if (sf > 0.01) {
    float ed = smoothstep(0.68, 1.38, r);
    float rays = pow(max(noise3(vec3(dir * 15.0, t * 7.5 - r * 2.4)), 0.0), 3.2);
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
`;

// ============================================================================
// 9. GPU-Instanced 2D Tactical HUD & 5x7 Bitmap Font Shaders
// ============================================================================
const VS_HUD = `${GLSL_HEADER}${GLSL_UNIFORMS_BLOCK}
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
`;

const FS_HUD = `${GLSL_HEADER}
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
`;

function annotateShaderSource(src) {
  return src
    .split('\n')
    .map((line, idx) => `${String(idx + 1).padStart(3, ' ')}: ${line}`)
    .join('\n');
}

function compileShader(gl, type, source, label) {
  const shader = gl.createShader(type);
  if (!shader) throw new Error(`WebGL2 createShader failed for ${label}`);
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const info = gl.getShaderInfoLog(shader) || 'unknown compile error';
    gl.deleteShader(shader);
    throw new Error(`WebGL2 shader compile error (${label}):\n${info}\n--- Source ---\n${annotateShaderSource(source)}`);
  }
  return shader;
}

function linkProgram(gl, vsSrc, fsSrc, label) {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vsSrc, `${label}.vert`);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fsSrc, `${label}.frag`);
  const prog = gl.createProgram();
  if (!prog) throw new Error(`WebGL2 createProgram failed for ${label}`);
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    const info = gl.getProgramInfoLog(prog) || 'unknown link error';
    gl.deleteProgram(prog);
    throw new Error(`WebGL2 program link error (${label}):\n${info}`);
  }
  return prog;
}

function bindUniformBlock(gl, prog, name, binding) {
  const idx = gl.getUniformBlockIndex(prog, name);
  if (idx !== gl.INVALID_INDEX) {
    gl.uniformBlockBinding(prog, idx, binding);
  }
}

export class WebGL2Renderer {
  constructor(canvas, options = {}) {
    const gl = canvas.getContext('webgl2', {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      powerPreference: 'high-performance',
      preserveDrawingBuffer: false,
    });
    if (!gl) {
      throw new Error('WebGL2 is not supported by this browser or GPU.');
    }

    this.canvas = canvas;
    this.gl = gl;
    this.width = Math.max(1, canvas.width | 0);
    this.height = Math.max(1, canvas.height | 0);
    this.perfMode = Boolean(options && options.perfMode);
    this.shadowSize = this.perfMode ? SHADOW_SIZE_PERF : SHADOW_SIZE_HIGH;

    // Feature probes
    this.extFloatBuf =
      gl.getExtension('EXT_color_buffer_float') ||
      gl.getExtension('EXT_color_buffer_half_float');
    this.extAniso =
      gl.getExtension('EXT_texture_filter_anisotropic') ||
      gl.getExtension('WEBKIT_EXT_texture_filter_anisotropic') ||
      gl.getExtension('MOZ_EXT_texture_filter_anisotropic');
    this.maxAniso = this.extAniso
      ? Math.min(8, gl.getParameter(this.extAniso.MAX_TEXTURE_MAX_ANISOTROPY_EXT) || 1)
      : 1;
    this.hdrFloatSupported = false;

    // Compile & link all shader programs
    this.perfModeLocs = {};
    this.programs = this._buildPrograms();
    this._syncPerfModeUniforms();

    // Shared UBOs (STREAM_DRAW for zero-stall per-frame buffer orphaning)
    this.uniformUbo = gl.createBuffer();
    gl.bindBuffer(gl.UNIFORM_BUFFER, this.uniformUbo);
    gl.bufferData(gl.UNIFORM_BUFFER, UNIFORMS_BYTES, gl.STREAM_DRAW);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, this.uniformUbo);

    this.lightsUbo = gl.createBuffer();
    gl.bindBuffer(gl.UNIFORM_BUFFER, this.lightsUbo);
    gl.bufferData(gl.UNIFORM_BUFFER, LIGHTS_BYTES, gl.STREAM_DRAW);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 1, this.lightsUbo);
    gl.bindBuffer(gl.UNIFORM_BUFFER, null);

    // Zero-GC per-frame reusable caches (WASM view auto-invalidates when memory.buffer grows)
    this._wasmBuffer = null;
    this._wasmF32 = null;
    this._depthAttachments = [gl.DEPTH_ATTACHMENT];
    this._colorAttachments = [gl.COLOR_ATTACHMENT0];
    this._stats = { drawCalls: 0, instances: 0, hudQuads: 0, lightCount: 0 };

    // Fullscreen triangle VAO/VBO (3 vertices covering clip space)
    this.fsVao = gl.createVertexArray();
    this.fsVbo = gl.createBuffer();
    gl.bindVertexArray(this.fsVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.fsVbo);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 8, 0);
    gl.bindVertexArray(null);

    // HUD instanced quad VAO + static corner VBO + dynamic HudQuad instance VBO
    this.hudVao = gl.createVertexArray();
    this.hudCornerVbo = gl.createBuffer();
    this.hudInstVbo = gl.createBuffer();
    this.hudInstCap = 0;
    gl.bindVertexArray(this.hudVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.hudCornerVbo);
    gl.bufferData(
      gl.ARRAY_BUFFER,
      new Float32Array([0, 0, 0, 1, 1, 0, 1, 0, 0, 1, 1, 1]),
      gl.STATIC_DRAW
    );
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 8, 0);
    gl.vertexAttribDivisor(0, 0);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.hudInstVbo);
    gl.bufferData(gl.ARRAY_BUFFER, 2048 * HUD_QUAD_STRIDE, gl.STREAM_DRAW);
    this.hudInstCap = 2048 * HUD_QUAD_STRIDE;
    for (let i = 0; i < 4; ++i) {
      const loc = 1 + i;
      gl.enableVertexAttribArray(loc);
      gl.vertexAttribPointer(loc, 4, gl.FLOAT, false, HUD_QUAD_STRIDE, i * 16);
      gl.vertexAttribDivisor(loc, 1);
    }
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);

    // Per-pass dynamic GpuInstance VBOs (avoids intra-frame GPU stalls across passes)
    this.passVbos = new Array(5);
    this.passCaps = new Array(5).fill(0);
    for (let p = 0; p < 5; ++p) {
      this.passVbos[p] = gl.createBuffer();
    }

    // Mesh cache (0..48)
    this.meshes = [];

    // Procedural textures (populated by uploadTextures)
    this.noiseTex = null;
    this.detailTex = null;
    this.groundTex = null;
    this.fontTex = null;

    // Shadow FBO + depth texture
    this.shadowTex = null;
    this.shadowFbo = null;
    this._createShadowTarget(this.shadowSize);

    // Size-dependent HDR + 3-level Kawase bloom targets
    this.hdrTex = null;
    this.depthRb = null;
    this.hdrFbo = null;
    this.bloomTex = [null, null, null];
    this.bloomFbo = [null, null, null];
    this.bloomSizes = [[1, 1], [1, 1], [1, 1]];
    this._createSizeDependentTargets(this.width, this.height);

    // Constant base GL state matching Metal / GLES3
    gl.frontFace(gl.CCW);
    gl.cullFace(gl.BACK);
    gl.disable(gl.CULL_FACE);
    gl.clearDepth(1.0);
    gl.clearColor(0.0, 0.0, 0.0, 1.0);
  }

  _f32View(memory) {
    const buf = memory.buffer;
    if (this._wasmBuffer !== buf) {
      this._wasmBuffer = buf;
      this._wasmF32 = new Float32Array(buf);
    }
    return this._wasmF32;
  }

  _buildPrograms() {
    const gl = this.gl;
    const p = {
      shadow: linkProgram(gl, VS_SHADOW, FS_SHADOW, 'shadow'),
      sky: linkProgram(gl, VS_SKY, FS_SKY, 'sky'),
      opaque: linkProgram(gl, VS_SCENE, FS_OPAQUE, 'opaque'),
      grass: linkProgram(gl, VS_SCENE, FS_GRASS, 'grass'),
      transparent: linkProgram(gl, VS_SCENE, FS_TRANSPARENT, 'transparent'),
      additive: linkProgram(gl, VS_SCENE, FS_ADDITIVE, 'additive'),
      bloomExtract: linkProgram(gl, VS_FULLSCREEN, FS_BLOOM_EXTRACT, 'bloom_extract'),
      bloomDown: linkProgram(gl, VS_FULLSCREEN, FS_BLOOM_DOWN, 'bloom_down'),
      bloomUp: linkProgram(gl, VS_FULLSCREEN, FS_BLOOM_UP, 'bloom_up'),
      composite: linkProgram(gl, VS_FULLSCREEN, FS_COMPOSITE, 'composite'),
      hud: linkProgram(gl, VS_HUD, FS_HUD, 'hud'),
    };

    // Bind UBOs
    for (const key of ['shadow', 'sky', 'opaque', 'grass', 'transparent', 'additive', 'composite', 'hud']) {
      bindUniformBlock(gl, p[key], 'FrameUniforms', 0);
    }
    bindUniformBlock(gl, p.opaque, 'PointLights', 1);
    bindUniformBlock(gl, p.grass, 'PointLights', 1);

    // Static texture unit assignments
    gl.useProgram(p.sky);
    gl.uniform1i(gl.getUniformLocation(p.sky, 'u_noise_tex'), 0);
    gl.uniform1i(gl.getUniformLocation(p.sky, 'u_detail_tex'), 1);

    gl.useProgram(p.opaque);
    gl.uniform1i(gl.getUniformLocation(p.opaque, 'u_shadow_tex'), 0);
    gl.uniform1i(gl.getUniformLocation(p.opaque, 'u_noise_tex'), 1);
    gl.uniform1i(gl.getUniformLocation(p.opaque, 'u_detail_tex'), 2);
    gl.uniform1i(gl.getUniformLocation(p.opaque, 'u_ground_tex'), 3);

    gl.useProgram(p.grass);
    gl.uniform1i(gl.getUniformLocation(p.grass, 'u_shadow_tex'), 0);
    gl.uniform1i(gl.getUniformLocation(p.grass, 'u_noise_tex'), 1);
    gl.uniform1i(gl.getUniformLocation(p.grass, 'u_ground_tex'), 3);

    gl.useProgram(p.transparent);
    gl.uniform1i(gl.getUniformLocation(p.transparent, 'u_noise_tex'), 0);

    gl.useProgram(p.bloomExtract);
    gl.uniform1i(gl.getUniformLocation(p.bloomExtract, 'u_src_tex'), 0);

    gl.useProgram(p.bloomDown);
    gl.uniform1i(gl.getUniformLocation(p.bloomDown, 'u_src_tex'), 0);

    gl.useProgram(p.bloomUp);
    gl.uniform1i(gl.getUniformLocation(p.bloomUp, 'u_src_tex'), 0);

    gl.useProgram(p.composite);
    gl.uniform1i(gl.getUniformLocation(p.composite, 'u_hdr_tex'), 0);
    gl.uniform1i(gl.getUniformLocation(p.composite, 'u_bloom_tex'), 1);

    gl.useProgram(p.hud);
    gl.uniform1i(gl.getUniformLocation(p.hud, 'u_font_tex'), 0);

    this.perfModeLocs = {
      opaque: gl.getUniformLocation(p.opaque, 'u_perf_mode'),
      grass: gl.getUniformLocation(p.grass, 'u_perf_mode'),
      transparent: gl.getUniformLocation(p.transparent, 'u_perf_mode'),
      additive: gl.getUniformLocation(p.additive, 'u_perf_mode'),
      composite: gl.getUniformLocation(p.composite, 'u_perf_mode'),
    };

    gl.useProgram(null);
    return p;
  }

  _syncPerfModeUniforms() {
    const gl = this.gl;
    const val = this.perfMode ? 1.0 : 0.0;
    for (const key of ['opaque', 'grass', 'transparent', 'additive', 'composite']) {
      const loc = this.perfModeLocs[key];
      if (loc !== null && loc !== undefined) {
        gl.useProgram(this.programs[key]);
        gl.uniform1f(loc, val);
      }
    }
    gl.useProgram(null);
  }

  _destroyShadowTarget() {
    const gl = this.gl;
    if (this.shadowFbo) gl.deleteFramebuffer(this.shadowFbo);
    if (this.shadowTex) gl.deleteTexture(this.shadowTex);
    this.shadowFbo = null;
    this.shadowTex = null;
  }

  _createShadowTarget(size = SHADOW_SIZE_HIGH) {
    const gl = this.gl;
    this._destroyShadowTarget();
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texImage2D(
      gl.TEXTURE_2D,
      0,
      gl.DEPTH_COMPONENT24,
      size,
      size,
      0,
      gl.DEPTH_COMPONENT,
      gl.UNSIGNED_INT,
      null
    );
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_FUNC, gl.LEQUAL);
    gl.bindTexture(gl.TEXTURE_2D, null);

    const fbo = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, tex, 0);
    gl.drawBuffers([gl.NONE]);
    gl.readBuffer(gl.NONE);
    const status = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
    if (status !== gl.FRAMEBUFFER_COMPLETE) {
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.deleteFramebuffer(fbo);
      gl.deleteTexture(tex);
      throw new Error(`WebGL2 shadow FBO incomplete: 0x${status.toString(16)}`);
    }
    gl.clearDepth(1.0);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);

    this.shadowTex = tex;
    this.shadowFbo = fbo;
    this.shadowSize = size;
  }

  setPerfMode(enabled) {
    const next = Boolean(enabled);
    const nextShadowSize = next ? SHADOW_SIZE_PERF : SHADOW_SIZE_HIGH;
    if (next === this.perfMode && this.shadowSize === nextShadowSize) {
      return;
    }
    this.perfMode = next;
    this._syncPerfModeUniforms();
    if (this.shadowSize !== nextShadowSize) {
      this._unbindSamplerUnits();
      this._createShadowTarget(nextShadowSize);
    }
  }

  _destroySizeDependentTargets() {
    const gl = this.gl;
    if (this.hdrFbo) gl.deleteFramebuffer(this.hdrFbo);
    if (this.hdrTex) gl.deleteTexture(this.hdrTex);
    if (this.depthRb) gl.deleteRenderbuffer(this.depthRb);
    for (let i = 0; i < 3; ++i) {
      if (this.bloomFbo[i]) gl.deleteFramebuffer(this.bloomFbo[i]);
      if (this.bloomTex[i]) gl.deleteTexture(this.bloomTex[i]);
      this.bloomFbo[i] = null;
      this.bloomTex[i] = null;
    }
    this.hdrFbo = null;
    this.hdrTex = null;
    this.depthRb = null;
  }

  _createColorTex(w, h, useFloat) {
    const gl = this.gl;
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texImage2D(
      gl.TEXTURE_2D,
      0,
      useFloat ? gl.RGBA16F : gl.RGBA8,
      w,
      h,
      0,
      gl.RGBA,
      useFloat ? gl.HALF_FLOAT : gl.UNSIGNED_BYTE,
      null
    );
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.bindTexture(gl.TEXTURE_2D, null);
    return tex;
  }

  _createSizeDependentTargets(width, height) {
    const gl = this.gl;
    this._destroySizeDependentTargets();
    const w = Math.max(1, width | 0);
    const h = Math.max(1, height | 0);
    this.width = w;
    this.height = h;

    const tryBuild = (useFloat) => {
      const hdrTex = this._createColorTex(w, h, useFloat);
      const depthRb = gl.createRenderbuffer();
      gl.bindRenderbuffer(gl.RENDERBUFFER, depthRb);
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, w, h);
      gl.bindRenderbuffer(gl.RENDERBUFFER, null);

      const hdrFbo = gl.createFramebuffer();
      gl.bindFramebuffer(gl.FRAMEBUFFER, hdrFbo);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, hdrTex, 0);
      gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, depthRb);
      const status = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      if (status !== gl.FRAMEBUFFER_COMPLETE) {
        gl.deleteFramebuffer(hdrFbo);
        gl.deleteTexture(hdrTex);
        gl.deleteRenderbuffer(depthRb);
        return false;
      }

      const bTex = [null, null, null];
      const bFbo = [null, null, null];
      const bSz = [
        [Math.max(1, w >> 1), Math.max(1, h >> 1)],
        [Math.max(1, w >> 2), Math.max(1, h >> 2)],
        [Math.max(1, w >> 3), Math.max(1, h >> 3)],
      ];
      for (let i = 0; i < 3; ++i) {
        bTex[i] = this._createColorTex(bSz[i][0], bSz[i][1], useFloat);
        bFbo[i] = gl.createFramebuffer();
        gl.bindFramebuffer(gl.FRAMEBUFFER, bFbo[i]);
        gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, bTex[i], 0);
        const st = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
        gl.bindFramebuffer(gl.FRAMEBUFFER, null);
        if (st !== gl.FRAMEBUFFER_COMPLETE) {
          gl.deleteFramebuffer(hdrFbo);
          gl.deleteTexture(hdrTex);
          gl.deleteRenderbuffer(depthRb);
          for (let j = 0; j <= i; ++j) {
            if (bFbo[j]) gl.deleteFramebuffer(bFbo[j]);
            if (bTex[j]) gl.deleteTexture(bTex[j]);
          }
          return false;
        }
      }

      this.hdrTex = hdrTex;
      this.depthRb = depthRb;
      this.hdrFbo = hdrFbo;
      this.bloomTex = bTex;
      this.bloomFbo = bFbo;
      this.bloomSizes = bSz;
      this.hdrFloatSupported = useFloat;
      return true;
    };

    if (!(this.extFloatBuf && tryBuild(true))) {
      if (!tryBuild(false)) {
        throw new Error('WebGL2 failed to create offscreen HDR/RGBA8 render targets.');
      }
    }
  }

  resize(width, height) {
    const w = Math.max(1, width | 0);
    const h = Math.max(1, height | 0);
    if (w === this.width && h === this.height) return;
    this._createSizeDependentTargets(w, h);
  }

  uploadTextures(exports, memory) {
    const gl = this.gl;
    exports.of_bake_textures();

    const dim = exports.of_tex_dim();
    const byteLen = dim * dim * 4;

    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 0);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, 0);

    const uploadRgba = (ptr) => {
      const tex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
      const bytes = new Uint8Array(memory.buffer, ptr, byteLen);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, dim, dim, 0, gl.RGBA, gl.UNSIGNED_BYTE, bytes);
      gl.generateMipmap(gl.TEXTURE_2D);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.REPEAT);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      if (this.extAniso && this.maxAniso > 1) {
        gl.texParameterf(gl.TEXTURE_2D, this.extAniso.TEXTURE_MAX_ANISOTROPY_EXT, this.maxAniso);
      }
      return tex;
    };

    this.noiseTex = uploadRgba(exports.of_noise_tex_ptr());
    this.detailTex = uploadRgba(exports.of_detail_tex_ptr());
    this.groundTex = uploadRgba(exports.of_ground_tex_ptr());

    // 128x48 R8 font atlas (UNPACK_ALIGNMENT = 1, UNPACK_FLIP_Y_WEBGL = false, NEAREST)
    const fw = exports.of_font_tex_width();
    const fh = exports.of_font_tex_height();
    const fptr = exports.of_font_tex_ptr();
    const fontTex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, fontTex);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    const fbytes = new Uint8Array(memory.buffer, fptr, fw * fh);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8, fw, fh, 0, gl.RED, gl.UNSIGNED_BYTE, fbytes);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
    gl.bindTexture(gl.TEXTURE_2D, null);
    this.fontTex = fontTex;

    // Free ~3 MiB CPU-side texture copies in WASM linear memory
    exports.of_release_textures();
  }

  uploadAllMeshes(exports, memory) {
    const count = exports.of_mesh_count();
    this.meshes = new Array(count).fill(null);
    for (let id = 0; id < count; ++id) {
      this.uploadMesh(id, exports, memory);
    }
  }

  uploadMesh(id, exports, memory) {
    const gl = this.gl;
    const prev = this.meshes[id];
    if (prev) {
      gl.deleteVertexArray(prev.vao);
      gl.deleteBuffer(prev.vbo);
      gl.deleteBuffer(prev.ibo);
      this.meshes[id] = null;
    }

    const vLen = exports.of_mesh_verts_len(id);
    const iLen = exports.of_mesh_indices_len(id);
    if (vLen === 0 || iLen === 0) return;

    const vPtr = exports.of_mesh_verts_ptr(id);
    const iPtr = exports.of_mesh_indices_ptr(id);

    const vao = gl.createVertexArray();
    const vbo = gl.createBuffer();
    const ibo = gl.createBuffer();

    gl.bindVertexArray(vao);

    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(memory.buffer, vPtr, vLen), gl.STATIC_DRAW);

    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, VERTEX_STRIDE, 0);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 3, gl.FLOAT, false, VERTEX_STRIDE, 12);
    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 2, gl.FLOAT, false, VERTEX_STRIDE, 24);
    gl.enableVertexAttribArray(3);
    gl.vertexAttribPointer(3, 4, gl.FLOAT, false, VERTEX_STRIDE, 32);

    // Enable instanced attribute slots (locations 4..9); buffer & byte offset are bound per batch
    for (let loc = 4; loc <= 9; ++loc) {
      gl.enableVertexAttribArray(loc);
      gl.vertexAttribDivisor(loc, 1);
    }

    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, ibo);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint32Array(memory.buffer, iPtr, iLen), gl.STATIC_DRAW);

    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, null);

    this.meshes[id] = { vao, vbo, ibo, indexCount: iLen };
  }

  _uploadPassInstances(pass, exports, f32) {
    const count = exports.of_instances_count(pass);
    if (count === 0) return 0;
    const gl = this.gl;
    const ptr = exports.of_instances_ptr(pass);
    const bytes = count * INSTANCE_STRIDE;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.passVbos[pass]);
    if (bytes > this.passCaps[pass]) {
      this.passCaps[pass] = Math.max(bytes, 4096 * INSTANCE_STRIDE);
    }
    // Orphan dynamic instance VBO before writing to eliminate implicit GPU sync stalls.
    gl.bufferData(gl.ARRAY_BUFFER, this.passCaps[pass], gl.STREAM_DRAW);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, f32, ptr >>> 2, count * 24);
    return count;
  }

  _drawPassBatches(pass, exports, enableBackfaceCull) {
    const gl = this.gl;
    const batchCount = exports.of_batch_count(pass);
    if (batchCount === 0) return 0;
    const vbo = this.passVbos[pass];
    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
    let draws = 0;
    let cullEnabled = false;
    for (let b = 0; b < batchCount; ++b) {
      const meshId = exports.of_batch_mesh_id(pass, b);
      const count = exports.of_batch_count_inst(pass, b);
      if (count === 0) continue;
      const mesh = this.meshes[meshId];
      if (!mesh || mesh.indexCount === 0) continue;

      const wantCull = enableBackfaceCull && isMeshBackfaceCullable(meshId);
      if (wantCull !== cullEnabled) {
        if (wantCull) {
          gl.enable(gl.CULL_FACE);
        } else {
          gl.disable(gl.CULL_FACE);
        }
        cullEnabled = wantCull;
      }

      const baseByte = exports.of_batch_first(pass, b) * INSTANCE_STRIDE;
      gl.bindVertexArray(mesh.vao);
      gl.vertexAttribPointer(4, 4, gl.FLOAT, false, INSTANCE_STRIDE, baseByte);
      gl.vertexAttribPointer(5, 4, gl.FLOAT, false, INSTANCE_STRIDE, baseByte + 16);
      gl.vertexAttribPointer(6, 4, gl.FLOAT, false, INSTANCE_STRIDE, baseByte + 32);
      gl.vertexAttribPointer(7, 4, gl.FLOAT, false, INSTANCE_STRIDE, baseByte + 48);
      gl.vertexAttribPointer(8, 4, gl.FLOAT, false, INSTANCE_STRIDE, baseByte + 64);
      gl.vertexAttribPointer(9, 4, gl.FLOAT, false, INSTANCE_STRIDE, baseByte + 80);

      gl.drawElementsInstanced(gl.TRIANGLES, mesh.indexCount, gl.UNSIGNED_INT, 0, count);
      draws += 1;
    }
    if (cullEnabled) {
      gl.disable(gl.CULL_FACE);
    }
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    return draws;
  }

  _unbindSamplerUnits() {
    const gl = this.gl;
    for (let u = 0; u < 4; ++u) {
      gl.activeTexture(gl.TEXTURE0 + u);
      gl.bindTexture(gl.TEXTURE_2D, null);
    }
  }

  render(exports, memory) {
    const gl = this.gl;
    const f32 = this._f32View(memory);
    let drawCalls = 0;
    let totalInstances = 0;

    // 0. Orphan & upload FrameUniforms UBO (zero JS allocations via WebGL2 srcOffset/length)
    const uPtr = exports.of_uniforms_ptr();
    const uLen = exports.of_uniforms_f32_len();
    const uOff = uPtr >>> 2;
    const shadowFade = f32[uOff + 51]; // sun_dir.w at float index 48 + 3

    gl.bindBuffer(gl.UNIFORM_BUFFER, this.uniformUbo);
    gl.bufferData(gl.UNIFORM_BUFFER, UNIFORMS_BYTES, gl.STREAM_DRAW);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, f32, uOff, uLen);

    // Orphan & upload PointLights UBO
    const lightCount = exports.of_lights_count();
    if (lightCount > 0) {
      const lPtr = exports.of_lights_ptr();
      gl.bindBuffer(gl.UNIFORM_BUFFER, this.lightsUbo);
      gl.bufferData(gl.UNIFORM_BUFFER, LIGHTS_BYTES, gl.STREAM_DRAW);
      gl.bufferSubData(gl.UNIFORM_BUFFER, 0, f32, lPtr >>> 2, lightCount * 8);
    }
    gl.bindBuffer(gl.UNIFORM_BUFFER, null);

    // Upload per-pass instance arrays up front
    const shadowCount = shadowFade > 0.01 ? this._uploadPassInstances(PASS_SHADOW, exports, f32) : 0;
    const opaqueCount = this._uploadPassInstances(PASS_OPAQUE, exports, f32);
    const grassCount = this._uploadPassInstances(PASS_GRASS, exports, f32);
    const transparentCount = this._uploadPassInstances(PASS_TRANSPARENT, exports, f32);
    const additiveCount = this._uploadPassInstances(PASS_ADDITIVE, exports, f32);
    totalInstances = opaqueCount + grassCount + transparentCount + additiveCount;

    // Prevent texture/FBO feedback hazards before shadow pass
    this._unbindSamplerUnits();

    // ------------------------------------------------------------------------
    // Pass 1: Directional Shadow Map (2048x2048 HIGH / 1024x1024 PERF DEPTH_COMPONENT24)
    // ------------------------------------------------------------------------
    if (shadowFade > 0.01) {
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.shadowFbo);
      gl.viewport(0, 0, this.shadowSize, this.shadowSize);
      gl.colorMask(false, false, false, false);
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(true);
      gl.disable(gl.BLEND);
      gl.disable(gl.CULL_FACE);
      gl.clear(gl.DEPTH_BUFFER_BIT);

      if (shadowCount > 0) {
        gl.enable(gl.POLYGON_OFFSET_FILL);
        gl.polygonOffset(2.5, 2.0);
        gl.useProgram(this.programs.shadow);
        drawCalls += this._drawPassBatches(PASS_SHADOW, exports, true);
        gl.disable(gl.POLYGON_OFFSET_FILL);
      }

      gl.colorMask(true, true, true, true);
    }

    // ------------------------------------------------------------------------
    // Pass 2: Main HDR Offscreen Scene (Opaque -> Grass -> Sky @ z=1.0 -> Transparent -> Additive)
    // ------------------------------------------------------------------------
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.hdrFbo);
    gl.viewport(0, 0, this.width, this.height);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    gl.disable(gl.CULL_FACE);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    // 2a. Opaque PBR (discard-free -> full Hardware Early-Z!) + 2b. Dedicated Lean Grass
    if (opaqueCount > 0 || grassCount > 0) {
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(true);
      gl.disable(gl.BLEND);
      gl.disable(gl.CULL_FACE);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.shadowTex);
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, this.noiseTex);
      gl.activeTexture(gl.TEXTURE2);
      gl.bindTexture(gl.TEXTURE_2D, this.detailTex);
      gl.activeTexture(gl.TEXTURE3);
      gl.bindTexture(gl.TEXTURE_2D, this.groundTex);

      if (opaqueCount > 0) {
        gl.useProgram(this.programs.opaque);
        drawCalls += this._drawPassBatches(PASS_OPAQUE, exports, true);
      }
      if (grassCount > 0) {
        gl.disable(gl.CULL_FACE);
        gl.useProgram(this.programs.grass);
        drawCalls += this._drawPassBatches(PASS_GRASS, exports, false);
      }
    }

    // 2c. Sky Dome LAST at NDC z = +1.0 (depth = 1.0, LEQUAL -> Early-Z skips ~70% occluded pixels)
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    gl.depthMask(false);
    gl.disable(gl.BLEND);
    gl.disable(gl.CULL_FACE);
    gl.useProgram(this.programs.sky);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.noiseTex);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, this.detailTex);
    gl.bindVertexArray(this.fsVao);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.bindVertexArray(null);
    drawCalls += 1;

    // 2d. Back-to-Front Sorted Transparent Pass (Clouds, Shield Domes, Weather)
    if (transparentCount > 0) {
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(false);
      gl.enable(gl.BLEND);
      gl.blendEquation(gl.FUNC_ADD);
      gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      gl.disable(gl.CULL_FACE);
      gl.useProgram(this.programs.transparent);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.noiseTex);
      drawCalls += this._drawPassBatches(PASS_TRANSPARENT, exports, false);
    }

    // 2e. Additive HDR Glow Pass (Blaster Bolts, Plumes, Beacons, Explosions)
    if (additiveCount > 0) {
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(false);
      gl.enable(gl.BLEND);
      gl.blendEquation(gl.FUNC_ADD);
      gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE, gl.ZERO, gl.ONE);
      gl.disable(gl.CULL_FACE);
      gl.useProgram(this.programs.additive);
      drawCalls += this._drawPassBatches(PASS_ADDITIVE, exports, false);
    }

    // TBDR optimization: discard hdrFbo depth attachment (never read after Pass 2)
    gl.invalidateFramebuffer(gl.FRAMEBUFFER, this._depthAttachments);

    // ------------------------------------------------------------------------
    // Passes 3..7: 3-Level Kawase HDR Bloom Pyramid (1/2 -> 1/4 -> 1/8 -> 1/4 -> 1/2)
    // Bypassed in PERF mode (skips 5 fullscreen passes).
    // ------------------------------------------------------------------------
    this._unbindSamplerUnits();
    gl.disable(gl.DEPTH_TEST);
    gl.depthMask(false);
    gl.bindVertexArray(this.fsVao);

    if (!this.perfMode) {
      // Extract HDR -> bloom_0
      gl.disable(gl.BLEND);
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomFbo[0]);
      gl.viewport(0, 0, this.bloomSizes[0][0], this.bloomSizes[0][1]);
      gl.useProgram(this.programs.bloomExtract);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.hdrTex);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      drawCalls += 1;

      // Downsample bloom_0 -> bloom_1
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomFbo[1]);
      gl.viewport(0, 0, this.bloomSizes[1][0], this.bloomSizes[1][1]);
      gl.useProgram(this.programs.bloomDown);
      gl.bindTexture(gl.TEXTURE_2D, this.bloomTex[0]);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      drawCalls += 1;

      // Downsample bloom_1 -> bloom_2
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomFbo[2]);
      gl.viewport(0, 0, this.bloomSizes[2][0], this.bloomSizes[2][1]);
      gl.bindTexture(gl.TEXTURE_2D, this.bloomTex[1]);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      drawCalls += 1;

      // Additive Upsample bloom_2 -> bloom_1
      gl.enable(gl.BLEND);
      gl.blendEquation(gl.FUNC_ADD);
      gl.blendFuncSeparate(gl.ONE, gl.ONE, gl.ONE, gl.ONE);
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomFbo[1]);
      gl.viewport(0, 0, this.bloomSizes[1][0], this.bloomSizes[1][1]);
      gl.useProgram(this.programs.bloomUp);
      gl.bindTexture(gl.TEXTURE_2D, this.bloomTex[2]);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      drawCalls += 1;

      // Additive Upsample bloom_1 -> bloom_0
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomFbo[0]);
      gl.viewport(0, 0, this.bloomSizes[0][0], this.bloomSizes[0][1]);
      gl.bindTexture(gl.TEXTURE_2D, this.bloomTex[1]);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      drawCalls += 1;
    }

    // ------------------------------------------------------------------------
    // Pass 8: ACES Filmic Composite + Single-Draw-Call Instanced 2D GPU HUD
    // (kept in one unbroken default-framebuffer TBDR render pass)
    // ------------------------------------------------------------------------
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, this.width, this.height);
    gl.disable(gl.BLEND);
    gl.useProgram(this.programs.composite);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.hdrTex);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, this.bloomTex[0]);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.bindVertexArray(null);
    drawCalls += 1;

    // Instanced 2D Tactical HUD + 5x7 Font Atlas
    const hudCount = exports.of_hud_quads_count();
    if (hudCount > 0) {
      const hudPtr = exports.of_hud_quads_ptr();
      const hudBytes = hudCount * HUD_QUAD_STRIDE;
      gl.bindBuffer(gl.ARRAY_BUFFER, this.hudInstVbo);
      if (hudBytes > this.hudInstCap) {
        this.hudInstCap = Math.max(hudBytes, 2048 * HUD_QUAD_STRIDE);
      }
      gl.bufferData(gl.ARRAY_BUFFER, this.hudInstCap, gl.STREAM_DRAW);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, f32, hudPtr >>> 2, hudCount * 16);
      gl.bindBuffer(gl.ARRAY_BUFFER, null);

      gl.enable(gl.BLEND);
      gl.blendEquation(gl.FUNC_ADD);
      gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      gl.useProgram(this.programs.hud);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.fontTex);
      gl.bindVertexArray(this.hudVao);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, hudCount);
      gl.bindVertexArray(null);
      drawCalls += 1;
    }

    // TBDR optimization: invalidate dead HDR & bloom color targets AFTER Composite + HUD
    // finish on FBO 0 so the default render pass is never split (never touch shadowFbo or null!).
    this._unbindSamplerUnits();
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.hdrFbo);
    gl.invalidateFramebuffer(gl.FRAMEBUFFER, this._colorAttachments);
    if (!this.perfMode) {
      for (let i = 0; i < 3; ++i) {
        gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomFbo[i]);
        gl.invalidateFramebuffer(gl.FRAMEBUFFER, this._colorAttachments);
      }
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);

    gl.useProgram(null);
    const stats = this._stats;
    stats.drawCalls = drawCalls;
    stats.instances = totalInstances;
    stats.hudQuads = hudCount;
    stats.lightCount = lightCount;
    return stats;
  }
}
