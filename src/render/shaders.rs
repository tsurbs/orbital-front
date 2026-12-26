//! Embedded Metal Shading Language (MSL) shaders compiled at startup via `newLibraryWithSource`.
//!
//! Includes:
//! - Directional shadow pass (`vs_shadow`)
//! - Physically inspired continuous space-to-ground sky + starfield + nebula (`vs_fullscreen`, `fs_sky`)
//! - Instanced Cook-Torrance PBR opaque pass with procedural detail IDs 0..6, 9-tap PCF shadows,
//!   up to 32 dynamic point lights, and altitude-fading aerial perspective (`vs_scene`, `fs_opaque`)
//! - Alpha-blended volumetric clouds (`detail_id == 5`) & holographic shield domes (`fs_transparent`)
//! - Additive HDR laser/beacon/explosion glow pass (`fs_additive`)
//! - 3-level Kawase HDR bloom pyramid (`fs_bloom_extract`, `fs_bloom_down`, `fs_bloom_up`)
//! - ACES Filmic tonemapping + re-entry plasma + speed streaks + damage vignette + dithering (`fs_composite`)
//! - Single-draw-call instanced 2D GPU HUD & bitmap font shader (`vs_hud`, `fs_hud`)

pub const SHADER_SOURCE: &str = r#"
#include <metal_stdlib>
using namespace metal;

struct VertexIn {
    packed_float3 position;
    packed_float3 normal;
    packed_float2 uv;
    packed_float4 color;
};

struct GpuInstance {
    float4x4 model;
    float4 color;
    float4 material; // [metallic, roughness, emissive, detail_id]
};

struct PointLight {
    float4 pos_radius;      // [x, y, z, radius]
    float4 color_intensity; // [r, g, b, intensity]
};

struct FrameUniforms {
    float4x4 view_proj;
    float4x4 shadow_vp;
    float4 camera_pos;    // xyz = eye, w = altitude_m
    float4 camera_fwd;    // xyz = forward, w = aspect
    float4 camera_right;  // xyz = right, w = tan_half_fov * aspect
    float4 camera_up;     // xyz = up, w = tan_half_fov
    float4 sun_dir;       // xyz = dir toward sun, w = shadow_fade
    float4 sun_color;     // rgb = sun color, w = time
    float4 screen_params; // [w, h, 1/w, 1/h]
    float4 fx_params;     // [reentry, damage_flash, speed_factor, light_count]
};

struct HudQuad {
    float4 rect;
    float4 uv_rect;
    float4 color;
    float4 params;
};

struct FullscreenOut {
    float4 position [[position]];
    float2 uv;
};

struct SceneOut {
    float4 position [[position]];
    float3 world_pos;
    float3 local_pos;
    float3 world_normal;
    float2 uv;
    float4 vert_color;
    float4 inst_color;
    float4 material;
    float4 shadow_pos;
};

// ---------------------------------------------------------------------------
// Fast Procedural Noise & Hashing (Zero External Textures)
// ---------------------------------------------------------------------------

static inline float hash21(float2 p) {
    float3 p3 = fract(float3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

static inline float hash31(float3 p) {
    p = fract(p * 0.1031);
    p += dot(p, p.zyx + 31.32);
    return fract((p.x + p.y) * p.z);
}

static inline float3 hash33(float3 p) {
    p = fract(p * float3(0.1031, 0.1030, 0.0973));
    p += dot(p, p.yxz + 33.33);
    return fract((p.xxy + p.yxx) * p.zyx);
}

static inline float noise2(float2 p) {
    float2 i = floor(p);
    float2 f = fract(p);
    float2 u = f * f * (3.0 - 2.0 * f);
    float a = hash21(i);
    float b = hash21(i + float2(1.0, 0.0));
    float c = hash21(i + float2(0.0, 1.0));
    float d = hash21(i + float2(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

static inline float fbm2(float2 p) {
    float v = 0.0;
    float a = 0.5;
    float2x2 rot = float2x2(0.80, -0.60, 0.60, 0.80);
    for (int i = 0; i < 4; ++i) {
        v += a * noise2(p);
        p = rot * p * 2.03 + float2(17.1, 31.7);
        a *= 0.5;
    }
    return v;
}

static inline float noise3(float3 p) {
    float3 i = floor(p);
    float3 f = fract(p);
    float3 u = f * f * (3.0 - 2.0 * f);
    float n000 = hash31(i + float3(0, 0, 0));
    float n100 = hash31(i + float3(1, 0, 0));
    float n010 = hash31(i + float3(0, 1, 0));
    float n110 = hash31(i + float3(1, 1, 0));
    float n001 = hash31(i + float3(0, 0, 1));
    float n101 = hash31(i + float3(1, 0, 1));
    float n011 = hash31(i + float3(0, 1, 1));
    float n111 = hash31(i + float3(1, 1, 1));
    float nx00 = mix(n000, n100, u.x);
    float nx10 = mix(n010, n110, u.x);
    float nx01 = mix(n001, n101, u.x);
    float nx11 = mix(n011, n111, u.x);
    return mix(mix(nx00, nx10, u.y), mix(nx01, nx11, u.y), u.z);
}

static inline float fbm3(float3 p) {
    float v = 0.0;
    float a = 0.5;
    for (int i = 0; i < 4; ++i) {
        v += a * noise3(p);
        p = p * 2.05 + float3(13.7, 29.3, 41.1);
        a *= 0.5;
    }
    return v;
}

static inline float3x3 cofactor3x3(float4x4 m) {
    float3 c0 = m[0].xyz;
    float3 c1 = m[1].xyz;
    float3 c2 = m[2].xyz;
    return float3x3(cross(c1, c2), cross(c2, c0), cross(c0, c1));
}

// ---------------------------------------------------------------------------
// Shadow Pass (Depth-Only Directional Orthographic)
// ---------------------------------------------------------------------------

vertex float4 vs_shadow(
    const device VertexIn* verts [[buffer(0)]],
    const device GpuInstance* insts [[buffer(1)]],
    constant FrameUniforms& u [[buffer(2)]],
    uint vid [[vertex_id]],
    uint iid [[instance_id]]
) {
    float3 pos = float3(verts[vid].position);
    float4 world_pos = insts[iid].model * float4(pos, 1.0);
    return u.shadow_vp * world_pos;
}

// ---------------------------------------------------------------------------
// Full-Screen Triangle + Space-to-Ground Procedural Sky & Starfield
// ---------------------------------------------------------------------------

vertex FullscreenOut vs_fullscreen(uint vid [[vertex_id]]) {
    FullscreenOut out;
    if (vid == 0) {
        out.position = float4(-1.0,  1.0, 0.0, 1.0);
        out.uv = float2(0.0, 0.0);
    } else if (vid == 1) {
        out.position = float4(-1.0, -3.0, 0.0, 1.0);
        out.uv = float2(0.0, 2.0);
    } else {
        out.position = float4( 3.0,  1.0, 0.0, 1.0);
        out.uv = float2(2.0, 0.0);
    }
    return out;
}

static inline float3 to_linear(float3 c) {
    return pow(max(c, float3(0.0)), float3(2.2));
}

static inline float3 eval_star_layer(float3 dir, float scale, float density, float time) {
    float3 p = dir * scale;
    float3 cell = floor(p);
    float3 f = fract(p) - 0.5;
    float3 rnd = hash33(cell);
    float exist = step(density, rnd.z);
    float3 star_offset = (rnd - 0.5) * 0.68;
    float d = length(f - star_offset);
    float core = exp(-d * d * 85.0) * exist;
    float twinkle = 0.82 + 0.18 * sin(time * (2.5 + rnd.x * 5.0) + rnd.y * 40.0);
    float lum = pow(rnd.x, 2.0) * 5.5 + 0.45;
    // Star temperature palette: blue-white, pure white, warm amber
    float3 tint = mix(float3(0.45, 0.72, 1.0), float3(1.0, 0.72, 0.42), rnd.y);
    return tint * (core * lum * twinkle);
}

static inline float3 compute_atmo_sky(float3 ray_dir, float3 sun_dir, float3 sun_col, float alt) {
    float space_t = smoothstep(900.0, 2750.0, alt);
    float high_t = smoothstep(200.0, 1600.0, alt);
    float horizon_y = -0.02 - 0.14 * smoothstep(250.0, 3200.0, alt);
    float elev = saturate((ray_dir.y - horizon_y) / max(1.0 - horizon_y, 0.15));

    float sun_dot = max(dot(ray_dir, sun_dir), 0.0);
    float sun_horiz = pow(sun_dot, 3.0);

    float3 zenith_low = float3(0.010, 0.088, 0.44);
    float3 zenith_high = float3(0.002, 0.012, 0.080);
    float3 zenith = mix(zenith_low, zenith_high, high_t);

    float3 horiz_cool = float3(0.10, 0.30, 0.68);
    float3 horiz_warm = float3(0.76, 0.40, 0.14);
    float3 horizon = mix(horiz_cool, horiz_warm, 0.20 + 0.68 * sun_horiz);

    float3 day_sky = mix(horizon, zenith, pow(elev, 0.40));

    // Warm sunlit canyon bounce below horizon in low atmosphere
    if (ray_dir.y < horizon_y) {
        float below = saturate((horizon_y - ray_dir.y) * 5.5);
        float3 ground_haze = mix(float3(0.18, 0.11, 0.07), float3(0.025, 0.06, 0.15), high_t);
        day_sky = mix(horizon, ground_haze, below);
    }

    // Mie forward scattering halo around sun
    float mie = pow(sun_dot, 8.0) * 0.35 + pow(sun_dot, 64.0) * 1.10;
    day_sky += sun_col * mie * (1.0 - 0.65 * space_t);

    // Subtle atmospheric turquoise limb glow visible while ascending through upper atmosphere
    float limb_band = exp(-pow((ray_dir.y - horizon_y) * 14.0, 2.0));
    float limb_vis = smoothstep(600.0, 1800.0, alt) * (1.0 - smoothstep(2600.0, 3900.0, alt));
    float3 limb_glow = float3(0.08, 0.52, 1.35) * limb_band * limb_vis * (0.45 + 0.55 * sun_horiz);

    return day_sky * (1.0 - space_t) + limb_glow;
}

fragment float4 fs_sky(FullscreenOut in [[stage_in]], constant FrameUniforms& u [[buffer(0)]]) {
    float2 ndc = float2(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
    float3 ray_dir = normalize(
        u.camera_fwd.xyz +
        ndc.x * u.camera_right.w * u.camera_right.xyz +
        ndc.y * u.camera_up.w * u.camera_up.xyz
    );

    float alt = u.camera_pos.w;
    float3 sun_dir = normalize(u.sun_dir.xyz);
    float3 sun_col = to_linear(u.sun_color.rgb);
    float time = u.sun_color.w;

    float space_t = smoothstep(900.0, 2750.0, alt);
    float star_vis = smoothstep(750.0, 2400.0, alt);

    float3 col = compute_atmo_sky(ray_dir, sun_dir, sun_col, alt);

    // Deep space velvet backdrop + subtle galactic nebula ribbon + multi-layer crisp starfield
    float3 space_bg = float3(0.0012, 0.0020, 0.0055);
    if (star_vis > 0.005) {
        float3 gal_axis = normalize(float3(0.32, 0.80, -0.50));
        float gal_d = dot(ray_dir, gal_axis);
        float band = exp(-gal_d * gal_d * 10.0);
        float neb_n = fbm3(ray_dir * 3.8 + float3(1.2, 4.5, 2.1));
        float neb_detail = fbm3(ray_dir * 9.0 - float3(2.0, 1.0, 3.0));
        float3 nebula = mix(float3(0.008, 0.022, 0.068), float3(0.042, 0.018, 0.062), neb_detail)
            * band * smoothstep(0.30, 0.85, neb_n) * 1.25;

        float3 stars = eval_star_layer(ray_dir, 125.0, 0.945, time)
                     + eval_star_layer(ray_dir, 235.0, 0.958, time) * 0.75
                     + eval_star_layer(ray_dir, 380.0, 0.968, time) * 0.48;
        // Fade stars near horizon in transitional atmosphere
        float star_mask = star_vis * mix(saturate(ray_dir.y * 2.5 + 0.15), 1.0, space_t);
        col += (space_bg + nebula) * space_t + stars * star_mask;
    } else {
        col += space_bg * space_t;
    }

    // Crisp blazing HDR solar disc + space corona flare
    float sun_dot = max(dot(ray_dir, sun_dir), 0.0);
    float sun_disc = smoothstep(0.9988, 0.9996, sun_dot);
    float sun_corona = pow(sun_dot, 280.0) * 2.8 + pow(sun_dot, 24.0) * 0.28 * space_t;
    col += sun_col * (sun_disc * 20.0 + sun_corona);

    return float4(col, 1.0);
}

// ---------------------------------------------------------------------------
// Main 3D Instanced Geometry Vertex Shader
// ---------------------------------------------------------------------------

vertex SceneOut vs_scene(
    const device VertexIn* verts [[buffer(0)]],
    const device GpuInstance* insts [[buffer(1)]],
    constant FrameUniforms& u [[buffer(2)]],
    uint vid [[vertex_id]],
    uint iid [[instance_id]]
) {
    VertexIn v = verts[vid];
    GpuInstance inst = insts[iid];

    float3 local_p = float3(v.position);
    float3 local_n = float3(v.normal);
    float4 world_p = inst.model * float4(local_p, 1.0);

    float3x3 nmat = cofactor3x3(inst.model);
    float3 wn = nmat * local_n;
    float wn_len = length(wn);
    wn = (wn_len > 1e-5) ? (wn / wn_len) : float3(0.0, 1.0, 0.0);

    float3 obj_scale = float3(
        length(inst.model[0].xyz),
        length(inst.model[1].xyz),
        length(inst.model[2].xyz)
    );

    SceneOut out;
    out.position = u.view_proj * world_p;
    out.world_pos = world_p.xyz;
    out.local_pos = local_p * obj_scale;
    out.world_normal = wn;
    out.uv = float2(v.uv);
    out.vert_color = float4(v.color);
    out.inst_color = inst.color;
    out.material = inst.material;
    out.shadow_pos = u.shadow_vp * world_p;
    return out;
}

// ---------------------------------------------------------------------------
// 9-Tap Rotated Poisson PCF Directional Shadow Sampling
// ---------------------------------------------------------------------------

constant float2 POISSON_9[9] = {
    float2( 0.0000,  0.0000),
    float2( 0.5200,  0.2400),
    float2(-0.5600,  0.3400),
    float2( 0.1400, -0.6200),
    float2(-0.3800, -0.5200),
    float2( 0.8400, -0.3200),
    float2(-0.8200, -0.1800),
    float2( 0.2800,  0.8600),
    float2(-0.1800,  0.8200)
};

static inline float sample_shadow_pcf(
    depth2d<float> shadow_tex,
    float4 shadow_pos,
    float3 world_pos,
    float3 N,
    float3 L,
    float shadow_fade
) {
    if (shadow_fade <= 0.01) {
        return 1.0;
    }
    float3 proj = shadow_pos.xyz / max(shadow_pos.w, 1e-5);
    float2 uv = float2(proj.x * 0.5 + 0.5, 0.5 - proj.y * 0.5);
    if (uv.x < 0.01 || uv.x > 0.99 || uv.y < 0.01 || uv.y > 0.99 || proj.z <= 0.0 || proj.z >= 1.0) {
        return 1.0;
    }

    // Smooth edge fadeout near shadow cascade border
    float2 edge = min(uv, 1.0 - uv);
    float border_fade = smoothstep(0.01, 0.08, min(edge.x, edge.y));

    float ndotl = max(dot(N, L), 0.0);
    float bias = 0.0008 + 0.0022 * (1.0 - ndotl);
    float ref_depth = saturate(proj.z - bias);

    float angle = hash21(floor(world_pos.xz * 2.0)) * 6.2831853;
    float s = sin(angle);
    float c = cos(angle);
    float2x2 rot = float2x2(c, -s, s, c);

    constexpr sampler shadow_smp(
        coord::normalized,
        address::clamp_to_edge,
        filter::linear,
        compare_func::less_equal
    );

    float texel = 1.65 / 2048.0;
    float acc = 0.0;
    for (int i = 0; i < 9; ++i) {
        float2 off = (rot * POISSON_9[i]) * texel;
        acc += shadow_tex.sample_compare(shadow_smp, uv + off, ref_depth);
    }
    float lit = acc * (1.0 / 9.0);
    return mix(1.0, lit, shadow_fade * border_fade);
}

// ---------------------------------------------------------------------------
// Cook-Torrance PBR BRDF
// ---------------------------------------------------------------------------

static inline float3 eval_pbr_light(
    float3 N,
    float3 V,
    float3 L,
    float3 radiance,
    float3 albedo,
    float metallic,
    float roughness
) {
    float NdotL = max(dot(N, L), 0.0);
    if (NdotL <= 0.0001) {
        return float3(0.0);
    }
    float NdotV = max(dot(N, V), 0.001);
    float3 H = normalize(V + L);
    float NdotH = max(dot(N, H), 0.0);
    float HdotV = max(dot(H, V), 0.0);

    float a = max(roughness * roughness, 0.045);
    float a2 = a * a;
    float denom = NdotH * NdotH * (a2 - 1.0) + 1.0;
    float D = a2 / (3.14159265 * denom * denom + 1e-5);

    float k = (roughness + 1.0);
    k = (k * k) * 0.125;
    float Gv = NdotV / (NdotV * (1.0 - k) + k);
    float Gl = NdotL / (NdotL * (1.0 - k) + k);
    float G = Gv * Gl;

    float3 F0 = mix(float3(0.04), albedo, metallic);
    float3 F = F0 + (1.0 - F0) * pow(1.0 - HdotV, 5.0);

    float3 spec = (D * G * F) / (4.0 * NdotV * NdotL + 0.001);
    float3 kD = (1.0 - F) * (1.0 - metallic);
    return (kD * albedo * 0.31830988 + spec) * radiance * NdotL;
}

// ---------------------------------------------------------------------------
// Opaque Instanced PBR Fragment Shader (detail_id = 0, 1, 2, 3, 4, 6)
// ---------------------------------------------------------------------------

fragment float4 fs_opaque(
    SceneOut in [[stage_in]],
    bool is_front_facing [[front_facing]],
    constant FrameUniforms& u [[buffer(0)]],
    const device PointLight* lights [[buffer(1)]],
    depth2d<float> shadow_tex [[texture(0)]]
) {
    float3 N = normalize(in.world_normal);
    if (!is_front_facing) {
        N = -N;
    }

    float3 cam_eye = u.camera_pos.xyz;
    float cam_alt = u.camera_pos.w;
    float3 to_cam = cam_eye - in.world_pos;
    float dist = length(to_cam);
    float3 V = to_cam / max(dist, 1e-4);
    float3 L_sun = normalize(u.sun_dir.xyz);
    float3 sun_col = to_linear(u.sun_color.rgb);
    float time = u.sun_color.w;

    float3 albedo = to_linear(in.vert_color.rgb * in.inst_color.rgb);
    float metallic = saturate(in.material.x);
    float roughness = clamp(in.material.y, 0.08, 0.98);
    float vert_emissive = (in.vert_color.a < 0.99) ? (1.0 - in.vert_color.a) * 4.0 : 0.0;
    float emissive = max(in.material.z, 0.0) + vert_emissive;
    int detail_id = int(round(in.material.w));

    float3 extra_emissive = float3(0.0);
    float ao = 1.0;

    if (detail_id == 0) {
        // Standard sci-fi painted armor/alloy + subtle Fresnel silhouette rim
        float micro = (noise3(in.local_pos * 18.0) - 0.5) * 0.05;
        albedo = saturate(albedo * (1.0 + micro * 1.5));
        roughness = clamp(roughness + micro * 0.8, 0.14, 0.92);
        float rim = pow(1.0 - max(dot(N, V), 0.0), 3.4);
        extra_emissive += mix(float3(0.10, 0.26, 0.55), sun_col, 0.4) * rim * 0.14;
    } else if (detail_id == 1) {
        // Terrain: world-space triplanar canyon rock/sand strata, crevice AO, micro-relief
        float3 wp = in.world_pos;
        float warp = fbm2(wp.xz * 0.018) * 6.0;
        float strata = sin(wp.y * 0.55 + warp) * 0.5 + 0.5;
        float fine_grain = fbm3(wp * 0.35);
        float macro_var = fbm2(wp.xz * 0.009);
        float slope = 1.0 - saturate(N.y);

        float3 rock_band = mix(float3(0.14, 0.06, 0.03), float3(0.42, 0.21, 0.10), strata);
        float3 sand_var = mix(albedo * 0.84, albedo * 1.16, macro_var);
        albedo = mix(sand_var, albedo * 0.52 + rock_band * 0.58, smoothstep(0.16, 0.55, slope));
        albedo *= 0.82 + 0.36 * fine_grain;
        ao = mix(1.0, 0.72 + 0.28 * strata, smoothstep(0.20, 0.75, slope));
        roughness = clamp(mix(0.88, 0.72, slope) + (fine_grain - 0.5) * 0.14, 0.45, 0.96);

        // Subtle procedural rock normal relief
        float n_x = noise3(wp * 0.45 + float3(0.2, 0.0, 0.0)) - noise3(wp * 0.45 - float3(0.2, 0.0, 0.0));
        float n_z = noise3(wp * 0.45 + float3(0.0, 0.0, 0.2)) - noise3(wp * 0.45 - float3(0.0, 0.0, 0.2));
        N = normalize(N + float3(n_x, 0.0, n_z) * (0.14 + 0.18 * slope));
    } else if (detail_id == 2) {
        // Structures / Starfighters / Vehicles: crisp sci-fi hull panel seams & metallic wear
        float3 p = in.local_pos * 0.36;
        float3 grid = abs(fract(p) - 0.5);
        float seam_x = smoothstep(0.472, 0.496, grid.x);
        float seam_y = smoothstep(0.472, 0.496, grid.y);
        float seam_z = smoothstep(0.472, 0.496, grid.z);
        float seam = max(max(seam_x * (1.0 - abs(N.x)), seam_y * (1.0 - abs(N.y))), seam_z * (1.0 - abs(N.z)));
        float panel_tone = (hash31(floor(p)) - 0.5) * 0.12;
        float wear = noise3(in.local_pos * 1.4) * 0.05;
        albedo = saturate(albedo * (1.0 + panel_tone) * (1.0 - seam * 0.30) + wear * 0.03);
        roughness = clamp(roughness + seam * 0.20 - wear * 0.25, 0.12, 0.92);
        ao = 1.0 - seam * 0.24;
    } else if (detail_id == 3) {
        // Energy / Beacons / Glowing Subsystems: intense HDR emissive + scanlines + Fresnel
        float scan = 0.84 + 0.16 * sin(in.world_pos.y * 4.5 - time * 11.0);
        float rim = pow(1.0 - max(dot(N, V), 0.0), 2.2);
        emissive = max(emissive, 2.2) * scan;
        extra_emissive += albedo * (1.4 + 1.6 * rim);
    } else if (detail_id == 4) {
        // Capital Ship Hull: colossal warship armor plates, mid-hull trench ribs & disciplined glowing viewport bands
        float3 lp = in.local_pos;
        float dist_aa = 1.0 - smoothstep(900.0, 2600.0, dist);
        float3 macro_g = abs(fract(lp * 0.042) - 0.5);
        float macro_seam = smoothstep(0.465, 0.496, max(macro_g.x, macro_g.z)) * (0.4 + 0.6 * dist_aa);
        float plate_var = (hash31(floor(lp * 0.042)) - 0.5) * 0.14;

        // Recessed central docking/armor trench along mid-hull flanks
        float flank = smoothstep(0.55, 0.85, 1.0 - abs(N.y));
        float trench = smoothstep(10.0, 3.0, abs(lp.y)) * flank;
        albedo = saturate(albedo * (1.0 + plate_var) * (1.0 - macro_seam * 0.34 - trench * 0.42));
        ao = 1.0 - macro_seam * 0.28 - trench * 0.32;
        roughness = clamp(roughness + macro_seam * 0.16, 0.22, 0.86);

        // Disciplined horizontal glowing viewport strips concentrated along 2-3 deck bands near the trench/bridge
        float deck_band = exp(-pow((abs(lp.y) - 6.0) * 0.28, 2.0)) + 0.65 * exp(-pow((lp.y - 22.0) * 0.32, 2.0));
        float deck_slit = smoothstep(0.36, 0.48, 0.5 - abs(fract(lp.y * 0.22) - 0.5));
        float win_id = hash31(floor(float3(lp.x * 0.16, lp.y * 0.22, lp.z * 0.16)));
        float win_lit = step(0.72, win_id);
        float dash_z = smoothstep(0.18, 0.30, fract(lp.z * 0.16)) * smoothstep(0.86, 0.74, fract(lp.z * 0.16));
        float dash_x = smoothstep(0.18, 0.30, fract(lp.x * 0.16)) * smoothstep(0.86, 0.74, fract(lp.x * 0.16));
        float win_mask = flank * saturate(deck_band) * deck_slit * win_lit * max(dash_z, dash_x) * (0.35 + 0.65 * dist_aa);
        float3 win_col = mix(float3(1.0, 0.72, 0.30), float3(0.28, 0.82, 1.0), step(0.88, win_id));
        extra_emissive += win_col * win_mask * 1.9;
    } else if (detail_id == 6) {
        // Planet Sphere viewed from high altitude / low orbit: continents, canyons, oceans, swirling clouds, Rayleigh limb!
        float3 dir = normalize(in.local_pos);
        float cont_n = fbm3(dir * 16.0 + float3(2.3, 0.7, 1.9));
        float detail_n = fbm3(dir * 42.0 - float3(0.5, 2.1, 1.3));
        float coast = cont_n + (detail_n - 0.47) * 0.24;
        float land_mask = smoothstep(0.41, 0.47, coast);
        float shallow = smoothstep(0.37, 0.42, coast) * (1.0 - land_mask);

        float3 deep_ocean = float3(0.004, 0.025, 0.115);
        float3 shallow_sea = float3(0.014, 0.11, 0.24);
        float3 ocean = mix(deep_ocean, shallow_sea, shallow * 0.85 + detail_n * 0.25);

        float3 canyon = mix(float3(0.26, 0.10, 0.035), float3(0.58, 0.28, 0.11), detail_n);
        float3 highland = mix(canyon, float3(0.11, 0.18, 0.07), smoothstep(0.54, 0.72, cont_n));
        float3 surface = mix(ocean, highland, land_mask);

        // Swirling white atmospheric weather cloud bands
        float3 cloud_p = dir * 24.0 + float3(time * 0.005, 0.0, -time * 0.003);
        float swirl = fbm3(cloud_p + float3(fbm3(cloud_p * 1.6) * 1.1));
        float clouds = smoothstep(0.49, 0.68, swirl);
        surface = mix(surface, float3(0.92, 0.95, 1.0), clouds * 0.84);

        // Day/night terminator + warm sunset band + ocean specular + razor-sharp Rayleigh cyan horizon limb
        float ndotl_raw = dot(N, L_sun);
        float day = smoothstep(-0.18, 0.28, ndotl_raw);
        float sunset = exp(-pow((ndotl_raw - 0.02) * 7.5, 2.0));
        float3 H = normalize(V + L_sun);
        float ocean_spec = pow(max(dot(N, H), 0.0), 44.0) * (1.0 - land_mask) * (1.0 - clouds) * day * 0.85;

        float ndotv = max(dot(N, V), 0.0);
        float rim = pow(1.0 - ndotv, 6.5);
        float limb_lit = smoothstep(-0.22, 0.35, ndotl_raw);
        float3 rayleigh_limb = float3(0.05, 0.48, 1.95) * rim * (0.25 + 1.95 * limb_lit);
        float3 sunset_limb = float3(1.10, 0.28, 0.05) * sunset * (0.12 + 0.55 * rim);

        float3 lit_planet = surface * (sun_col * max(ndotl_raw, 0.0) * 2.15 + float3(0.012, 0.024, 0.055))
            + sun_col * ocean_spec
            + rayleigh_limb
            + sunset_limb;
        return float4(lit_planet, 1.0);
    }

    // Directional sun light with 9-tap soft PCF shadow
    float shadow = sample_shadow_pcf(shadow_tex, in.shadow_pos, in.world_pos, N, L_sun, u.sun_dir.w);
    float3 Lo = eval_pbr_light(N, V, L_sun, sun_col * 3.4, albedo, metallic, roughness) * shadow;

    // Altitude-adaptive Hemisphere ambient + sky/earthshine specular IBL
    float space_t = smoothstep(900.0, 2700.0, cam_alt);
    float3 sky_amb = mix(float3(0.09, 0.20, 0.46), float3(0.016, 0.028, 0.062), space_t);
    float3 gnd_amb = mix(float3(0.11, 0.062, 0.035), float3(0.04, 0.12, 0.28), space_t);
    float hemi = N.y * 0.5 + 0.5;
    float3 ambient_diff = mix(gnd_amb, sky_amb, hemi) * albedo * (1.0 - metallic * 0.7) * ao;

    // Approximate Fresnel sky reflection so metallic hulls and fighters gleam crisply
    float3 R = reflect(-V, N);
    float3 F0 = mix(float3(0.04), albedo, metallic);
    float3 F_ibl = F0 + (max(float3(1.0 - roughness), F0) - F0) * pow(1.0 - max(dot(N, V), 0.0), 5.0);
    float3 env_col = mix(gnd_amb * 0.90, sky_amb * 1.45, saturate(R.y * 0.5 + 0.5));
    float3 ambient_spec = env_col * F_ibl * (1.0 - roughness * 0.65) * ao * 0.72;

    Lo += ambient_diff + ambient_spec;

    // Dynamic point lights (up to 32: blaster bolts, explosions, engines, beacons)
    int light_count = min(int(u.fx_params.w), 32);
    for (int i = 0; i < light_count; ++i) {
        float3 lpos = lights[i].pos_radius.xyz;
        float radius = max(lights[i].pos_radius.w, 1.0);
        float3 to_l = lpos - in.world_pos;
        float d2 = dot(to_l, to_l);
        if (d2 >= radius * radius) {
            continue;
        }
        float d = sqrt(max(d2, 1e-4));
        float3 L = to_l / d;
        float falloff = saturate(1.0 - d / radius);
        float atten = (falloff * falloff) / (1.0 + 0.030 * d2);
        float3 lcol = to_linear(lights[i].color_intensity.rgb);
        float3 rad = lcol * (lights[i].color_intensity.w * atten * 2.6);
        Lo += eval_pbr_light(N, V, L, rad, albedo, metallic, roughness);
    }

    // Add self-illumination / HDR emissive
    Lo += albedo * emissive + extra_emissive;

    // Smooth aerial perspective fog in ground / low atmosphere (fades out cleanly above 900m)
    if (detail_id != 3) {
        float atmo_fog_strength = 1.0 - smoothstep(650.0, 1550.0, cam_alt);
        if (atmo_fog_strength > 0.005) {
            float fog_d = max(dist - 160.0, 0.0);
            float fog_t = (1.0 - exp(-fog_d * 0.00030)) * atmo_fog_strength * 0.84;
            float3 ray_d = normalize(in.world_pos - cam_eye);
            float sun_align = pow(max(dot(ray_d, L_sun), 0.0), 4.0);
            float3 fog_col = mix(float3(0.16, 0.34, 0.62), float3(0.68, 0.40, 0.18), 0.22 + 0.58 * sun_align);
            Lo = mix(Lo, fog_col, fog_t);
        }
    }

    // Orbital Rayleigh atmospheric horizon glow across the curved terrain apron when viewed from high altitude / space
    if (detail_id == 1 && cam_alt > 1400.0) {
        float orbit_vis = smoothstep(1400.0, 2900.0, cam_alt);
        float ndotv_t = max(dot(N, V), 0.0);
        float horizon_rim = pow(1.0 - ndotv_t, 2.8);
        float radial_edge = smoothstep(1600.0, 5600.0, length(in.world_pos.xz));
        float limb = saturate(horizon_rim * 0.85 + radial_edge * 0.55);
        Lo += float3(0.05, 0.42, 1.55) * limb * orbit_vis * 1.15;
    }

    return float4(Lo, 1.0);
}

// ---------------------------------------------------------------------------
// Alpha-Blended Transparent Pass: Volumetric CloudPuff & Holographic ShieldDome
// ---------------------------------------------------------------------------

fragment float4 fs_transparent(
    SceneOut in [[stage_in]],
    bool is_front_facing [[front_facing]],
    constant FrameUniforms& u [[buffer(0)]]
) {
    int detail_id = int(round(in.material.w));
    if (detail_id == 5 && !is_front_facing) {
        // Discard back faces on multi-lobe CloudPuff meshes so overlapping lobes never draw dark internal rings
        discard_fragment();
    }

    float3 N = normalize(in.world_normal);
    if (!is_front_facing) {
        N = -N;
    }

    float3 cam_eye = u.camera_pos.xyz;
    float3 to_cam = cam_eye - in.world_pos;
    float dist = length(to_cam);
    float3 V = to_cam / max(dist, 1e-4);
    float3 L_sun = normalize(u.sun_dir.xyz);
    float3 sun_col = to_linear(u.sun_color.rgb);
    float time = u.sun_color.w;

    float ndotv = max(dot(N, V), 0.0);

    if (detail_id == 5) {
        // Volumetric sunlit CloudPuff with soft feathered edges, Mie silver lining & smooth proximity fade
        float3 npos = in.world_pos * 0.009 + float3(time * 0.025, 0.0, time * 0.012);
        float billow = fbm3(npos);
        float edge = smoothstep(0.08, 0.78, pow(ndotv, 1.35));
        float density = edge * (0.58 + 0.58 * billow);

        // Smooth proximity fade so flying directly through clouds never hard-clips
        float near_fade = smoothstep(22.0, 165.0, dist);
        float far_fade = 1.0 - smoothstep(4500.0, 10000.0, dist);
        float alpha = saturate(density * in.inst_color.a * 0.68 * near_fade * far_fade);
        if (alpha < 0.01) {
            discard_fragment();
        }

        // Warm sunlit cream-white top + soft sky-blue ambient underside + forward Mie silver lining
        float sun_wrap = saturate(dot(N, L_sun) * 0.45 + 0.62);
        float3 view_ray = -V;
        float forward_mie = pow(max(dot(view_ray, L_sun), 0.0), 5.0);
        float3 base_tint = to_linear(in.vert_color.rgb * in.inst_color.rgb);
        float3 cloud_dark = float3(0.24, 0.36, 0.56) * base_tint;
        float3 cloud_lit = (sun_col * 1.32 + float3(0.14, 0.16, 0.20)) * base_tint;
        float3 col = mix(cloud_dark, cloud_lit, smoothstep(0.18, 0.90, sun_wrap * (0.78 + 0.34 * billow)));
        col += sun_col * forward_mie * (0.48 + 0.55 * (1.0 - ndotv));

        return float4(col, alpha);
    }

    // Holographic ShieldDome (translucent energy dome with hexagonal/wave scanlines + Fresnel rim)
    float3 base_col = to_linear(in.vert_color.rgb * in.inst_color.rgb);
    float fresnel = pow(1.0 - ndotv, 2.4);
    float wave = 0.5 + 0.5 * sin(in.local_pos.y * 8.0 - time * 5.0);
    float grid = smoothstep(0.42, 0.49, abs(fract(in.local_pos.x * 3.0) - 0.5))
               + smoothstep(0.42, 0.49, abs(fract(in.local_pos.z * 3.0) - 0.5));
    float alpha = saturate((0.08 + 0.62 * fresnel + 0.12 * saturate(grid) * wave) * in.inst_color.a);
    float emissive = max(in.material.z, 1.8);
    float3 col = base_col * (emissive * (0.85 + 1.55 * fresnel + 0.35 * wave));
    return float4(col, alpha);
}

// ---------------------------------------------------------------------------
// Additive HDR Glow Pass: Blaster Bolts, Skybeams, Explosions, Thrusters
// ---------------------------------------------------------------------------

fragment float4 fs_additive(
    SceneOut in [[stage_in]],
    bool is_front_facing [[front_facing]],
    constant FrameUniforms& u [[buffer(0)]]
) {
    float3 N = normalize(in.world_normal);
    if (!is_front_facing) {
        N = -N;
    }
    float3 V = normalize(u.camera_pos.xyz - in.world_pos);
    float time = u.sun_color.w;
    float ndotv = max(dot(N, V), 0.0);

    float3 base_col = to_linear(in.vert_color.rgb * in.inst_color.rgb);
    float vert_emissive = (in.vert_color.a < 0.99) ? (1.0 - in.vert_color.a) * 4.0 : 0.0;
    float emissive = max(in.material.z + vert_emissive, 2.0);

    // Hot white core + saturated outer glow halo
    float core = pow(ndotv, 2.2);
    float pulse = 0.88 + 0.12 * sin(in.world_pos.y * 0.22 - time * 8.0);
    float3 col = mix(base_col, float3(1.0, 0.97, 0.92), core * 0.26) * emissive * pulse;
    float alpha = saturate((0.28 + 0.72 * pow(ndotv, 0.65)) * in.inst_color.a);

    return float4(col, alpha);
}

// ---------------------------------------------------------------------------
// 3-Level Kawase HDR Bloom Pyramid
// ---------------------------------------------------------------------------

fragment float4 fs_bloom_extract(
    FullscreenOut in [[stage_in]],
    texture2d<float> src_tex [[texture(0)]]
) {
    constexpr sampler smp(coord::normalized, address::clamp_to_edge, filter::linear);
    float2 inv = 1.0 / float2(src_tex.get_width(), src_tex.get_height());
    float3 c0 = src_tex.sample(smp, in.uv + float2(-inv.x, -inv.y)).rgb;
    float3 c1 = src_tex.sample(smp, in.uv + float2( inv.x, -inv.y)).rgb;
    float3 c2 = src_tex.sample(smp, in.uv + float2(-inv.x,  inv.y)).rgb;
    float3 c3 = src_tex.sample(smp, in.uv + float2( inv.x,  inv.y)).rgb;

    // Karis-weighted average prevents single-pixel firefly flickering
    float w0 = 1.0 / (1.0 + max(c0.r, max(c0.g, c0.b)));
    float w1 = 1.0 / (1.0 + max(c1.r, max(c1.g, c1.b)));
    float w2 = 1.0 / (1.0 + max(c2.r, max(c2.g, c2.b)));
    float w3 = 1.0 / (1.0 + max(c3.r, max(c3.g, c3.b)));
    float3 avg = (c0 * w0 + c1 * w1 + c2 * w2 + c3 * w3) / max(w0 + w1 + w2 + w3, 1e-4);

    float luma = dot(avg, float3(0.2126, 0.7152, 0.0722));
    float threshold = 1.05;
    float knee = 0.45;
    float soft = clamp(luma - threshold + knee, 0.0, 2.0 * knee);
    soft = (soft * soft) / (4.0 * knee + 1e-4);
    float contrib = max(soft, luma - threshold) / max(luma, 1e-4);
    float3 bright = min(avg * contrib, float3(12.0));
    return float4(bright, 1.0);
}

fragment float4 fs_bloom_down(
    FullscreenOut in [[stage_in]],
    texture2d<float> src_tex [[texture(0)]]
) {
    constexpr sampler smp(coord::normalized, address::clamp_to_edge, filter::linear);
    float2 inv = 1.0 / float2(src_tex.get_width(), src_tex.get_height());
    float3 c = src_tex.sample(smp, in.uv).rgb * 0.5;
    c += src_tex.sample(smp, in.uv + float2(-inv.x, -inv.y)).rgb * 0.125;
    c += src_tex.sample(smp, in.uv + float2( inv.x, -inv.y)).rgb * 0.125;
    c += src_tex.sample(smp, in.uv + float2(-inv.x,  inv.y)).rgb * 0.125;
    c += src_tex.sample(smp, in.uv + float2( inv.x,  inv.y)).rgb * 0.125;
    return float4(c, 1.0);
}

fragment float4 fs_bloom_up(
    FullscreenOut in [[stage_in]],
    texture2d<float> src_tex [[texture(0)]]
) {
    constexpr sampler smp(coord::normalized, address::clamp_to_edge, filter::linear);
    float2 inv = 1.25 / float2(src_tex.get_width(), src_tex.get_height());
    float3 acc = src_tex.sample(smp, in.uv).rgb * 4.0;
    acc += (src_tex.sample(smp, in.uv + float2(-inv.x, 0.0)).rgb
          + src_tex.sample(smp, in.uv + float2( inv.x, 0.0)).rgb
          + src_tex.sample(smp, in.uv + float2(0.0, -inv.y)).rgb
          + src_tex.sample(smp, in.uv + float2(0.0,  inv.y)).rgb) * 2.0;
    acc += (src_tex.sample(smp, in.uv + float2(-inv.x, -inv.y)).rgb
          + src_tex.sample(smp, in.uv + float2( inv.x, -inv.y)).rgb
          + src_tex.sample(smp, in.uv + float2(-inv.x,  inv.y)).rgb
          + src_tex.sample(smp, in.uv + float2( inv.x,  inv.y)).rgb);
    return float4(acc * (1.0 / 16.0), 1.0);
}

// ---------------------------------------------------------------------------
// Final Composite: Bloom + Re-Entry Plasma + Speed Streaks + ACES Filmic + sRGB
// ---------------------------------------------------------------------------

static inline float3 aces_filmic(float3 x) {
    return saturate((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14));
}

fragment float4 fs_composite(
    FullscreenOut in [[stage_in]],
    constant FrameUniforms& u [[buffer(0)]],
    texture2d<float> hdr_tex [[texture(0)]],
    texture2d<float> bloom_tex [[texture(1)]]
) {
    constexpr sampler smp(coord::normalized, address::clamp_to_edge, filter::linear);
    float3 hdr = hdr_tex.sample(smp, in.uv).rgb;
    float3 bloom = bloom_tex.sample(smp, in.uv).rgb;
    float3 col = hdr + bloom * 0.42;

    float2 centered = in.uv * 2.0 - 1.0;
    float r = length(centered);
    float2 dir = centered / max(r, 1e-4);
    float time = u.sun_color.w;

    // Fiery orange-amber atmospheric re-entry screen-edge plasma glow (seamless 360-deg 3D noise!)
    float reentry = saturate(u.fx_params.x);
    if (reentry > 0.005) {
        float edge = smoothstep(0.66, 1.42, r);
        float streak_n = fbm3(float3(dir * 5.2, r * 3.2 - time * 5.5));
        float plasma = edge * (0.48 + 0.95 * streak_n) * reentry;
        float3 fire_col = mix(float3(1.55, 0.26, 0.03), float3(2.6, 1.15, 0.28), streak_n);
        col += fire_col * plasma * 0.85;
    }

    // Afterburner / boost radial speed streaks (seamless 360-deg 3D noise!)
    float speed_fx = saturate(u.fx_params.z);
    if (speed_fx > 0.01) {
        float edge = smoothstep(0.60, 1.35, r);
        float rays = pow(noise3(float3(dir * 14.0, time * 7.5 - r * 2.4)), 3.2);
        col += float3(0.32, 0.72, 1.20) * edge * rays * speed_fx * 0.65;
        col *= 1.0 - edge * speed_fx * 0.12;
    }

    // Subtle cinematic edge framing vignette
    col *= 1.0 - smoothstep(0.85, 1.60, r) * 0.16;

    // ACES Filmic tonemapping -> sRGB
    float3 mapped = aces_filmic(col * 0.92);
    float3 srgb = pow(max(mapped, float3(0.0)), float3(1.0 / 2.2));

    // Crimson damage directional pulse vignette (applied post-tonemap for crisp feedback)
    float dmg = saturate(u.fx_params.y);
    if (dmg > 0.005) {
        float dmg_edge = smoothstep(0.35, 1.18, r) * dmg;
        srgb = mix(srgb, float3(0.95, 0.08, 0.06), saturate(dmg_edge * 0.75));
    }

    // Subtle 1/255 triangular dither prevents 8-bit banding in smooth sky gradients
    float dither = (hash21(in.position.xy) - 0.5) * (1.0 / 255.0);
    srgb = saturate(srgb + dither);

    return float4(srgb, 1.0);
}

// ---------------------------------------------------------------------------
// Instanced GPU 2D HUD & Bitmap Font Pass
// ---------------------------------------------------------------------------

struct HudOut {
    float4 position [[position]];
    float2 local_uv;  // 0..1 across quad
    float2 px_size;   // width, height in pixels (or line length, half-width)
    float2 font_uv;   // atlas uv for glyph mode
    float4 color;
    float4 params;
};

constant float2 QUAD_CORNERS[6] = {
    float2(0.0, 0.0),
    float2(0.0, 1.0),
    float2(1.0, 0.0),
    float2(1.0, 0.0),
    float2(0.0, 1.0),
    float2(1.0, 1.0)
};

vertex HudOut vs_hud(
    const device HudQuad* quads [[buffer(0)]],
    constant FrameUniforms& u [[buffer(1)]],
    uint vid [[vertex_id]],
    uint iid [[instance_id]]
) {
    HudQuad q = quads[iid];
    float2 c = QUAD_CORNERS[vid];
    float mode = q.params.x;

    float2 px;
    float2 px_size;
    float2 local_uv = c;

    if (mode > 3.5) {
        // Mode 4: Oriented line segment from (x0, y0) to (x1, y1)
        float2 p0 = q.rect.xy;
        float2 p1 = q.rect.zw;
        float2 delta = p1 - p0;
        float len = max(length(delta), 0.001);
        float2 dir = delta / len;
        float2 nrm = float2(-dir.y, dir.x);
        float half_w = q.params.y + 1.25;
        float ext = 1.25;
        float along = mix(-ext, len + ext, c.x);
        float across = mix(-half_w, half_w, c.y);
        px = p0 + dir * along + nrm * across;
        px_size = float2(len, q.params.y);
        local_uv = float2(along, across);
    } else {
        px = q.rect.xy + c * q.rect.zw;
        px_size = q.rect.zw;
    }

    float2 ndc = float2(
        (px.x * u.screen_params.z) * 2.0 - 1.0,
        1.0 - (px.y * u.screen_params.w) * 2.0
    );

    HudOut out;
    out.position = float4(ndc, 0.0, 1.0);
    out.local_uv = local_uv;
    out.px_size = px_size;
    out.font_uv = mix(q.uv_rect.xy, q.uv_rect.zw, c);
    out.color = q.color;
    out.params = q.params;
    return out;
}

fragment float4 fs_hud(
    HudOut in [[stage_in]],
    texture2d<float> font_tex [[texture(0)]]
) {
    int mode = int(round(in.params.x));
    float4 col = in.color;

    if (mode == 1) {
        // Mode 1: Crisp 5x7 bitmap font glyph with subtle 1-texel dark drop shadow
        constexpr sampler font_smp(coord::normalized, address::clamp_to_edge, filter::nearest);
        float glyph = font_tex.sample(font_smp, in.font_uv).r;
        float2 sh_uv = in.font_uv - float2(1.0 / 128.0, 1.0 / 48.0);
        float in_bounds = step(1.0 / 7.0, in.local_uv.y);
        float shadow = font_tex.sample(font_smp, sh_uv).r * in_bounds * in.params.y * 0.68;
        if (glyph > 0.5) {
            return col;
        }
        if (shadow > 0.1) {
            return float4(0.01, 0.02, 0.04, shadow * col.a);
        }
        discard_fragment();
    } else if (mode == 0) {
        // Mode 0: Anti-aliased rounded rect or rounded rect outline
        float2 half_sz = in.px_size * 0.5;
        float2 p = (in.local_uv - 0.5) * in.px_size;
        float r = min(in.params.y, min(half_sz.x, half_sz.y));
        float2 q = abs(p) - (half_sz - float2(r));
        float dist = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
        float alpha = 1.0 - smoothstep(-0.75, 0.75, dist);
        if (in.params.z > 0.5) {
            float inner = 1.0 - smoothstep(-0.75, 0.75, dist + in.params.z);
            alpha = saturate(alpha - inner);
        }
        col.a *= alpha;
        if (col.a < 0.005) {
            discard_fragment();
        }
        return col;
    } else if (mode == 2) {
        // Mode 2: Anti-aliased circle, ring, or clockwise radial arc (12 o'clock origin)
        float rad = min(in.px_size.x, in.px_size.y) * 0.5;
        float2 p = (in.local_uv - 0.5) * 2.0;
        float d = length(p);
        float aa = max(1.5 / max(rad, 1.0), 0.02);
        float alpha = 1.0 - smoothstep(1.0 - aa, 1.0 + aa, d);
        if (in.params.y > 0.001) {
            float inner = smoothstep(in.params.y - aa, in.params.y + aa, d);
            alpha *= inner;
        }
        if (in.params.z > 0.001) {
            // Clockwise angle from top (0 = 12 o'clock, 1 = full circle)
            float ang = atan2(p.x, -p.y);
            float norm_ang = fract(ang / 6.2831853 + 1.0);
            alpha *= step(norm_ang, in.params.z);
        }
        col.a *= alpha;
        if (col.a < 0.005) {
            discard_fragment();
        }
        return col;
    } else if (mode == 3) {
        // Mode 3: Anti-aliased diamond or hollow diamond ring
        float rad = min(in.px_size.x, in.px_size.y) * 0.5;
        float2 p = abs((in.local_uv - 0.5) * 2.0);
        float d = p.x + p.y;
        float aa = max(2.0 / max(rad, 1.0), 0.03);
        float alpha = 1.0 - smoothstep(1.0 - aa, 1.0 + aa, d);
        if (in.params.y > 0.001) {
            alpha *= smoothstep(in.params.y - aa, in.params.y + aa, d);
        }
        col.a *= alpha;
        if (col.a < 0.005) {
            discard_fragment();
        }
        return col;
    } else {
        // Mode 4: Crisp anti-aliased capsule line segment
        float len = in.px_size.x;
        float half_w = in.px_size.y;
        float clamped_x = clamp(in.local_uv.x, 0.0, len);
        float d = length(float2(in.local_uv.x - clamped_x, in.local_uv.y));
        float alpha = 1.0 - smoothstep(half_w - 0.75, half_w + 0.75, d);
        col.a *= alpha;
        if (col.a < 0.005) {
            discard_fragment();
        }
        return col;
    }
}
"#;
