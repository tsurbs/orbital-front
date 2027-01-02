//! Shared world geometry, spatial clearance, biome palette, and architectural box-emitter
//! utilities deduplicated across `architecture`, `floorplan`, `outpost`, `cover`, `foliage`,
//! `dressing`, and `world::mod`.

use crate::math::{Aabb, Mat4, Quat, Vec2, Vec3, clamp};
use crate::terrain_math::{BiomeId, LandingPadSpec, MapSpec};
use crate::types::{Faction, MeshId, PointLight, RenderInstance};
use crate::world::architecture::{
    ArchBox, ArchBoxKind, ArchitectureWorld, BuildingInstance, NavGraph,
};
use crate::world::foliage::VisualCullMeta;

// -----------------------------------------------------------------------------
// 1. 2D / 3D Spatial & Clearance Primitives
// -----------------------------------------------------------------------------

#[inline]
pub(crate) fn dist_point_to_segment_2d(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq < 1e-4 {
        return (p - a).length();
    }
    let t = clamp((p - a).dot(ab) / len_sq, 0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// Returns `true` if `p` lies within `min_dist` of any closed loop in `map.tank_lanes`.
#[inline(never)]
pub(crate) fn point_near_tank_lanes(map: &MapSpec, p: Vec2, min_dist: f32) -> bool {
    for lane in &map.tank_lanes {
        for k in 0..lane.len() {
            if dist_point_to_segment_2d(p, lane[k], lane[(k + 1) % lane.len()]) < min_dist {
                return true;
            }
        }
    }
    false
}

/// Returns `true` if `(x, z)` intrudes on `pad`'s circular apron (`pad.radius + pad_extra`)
/// or (when `lat_max > 0.0`) its forward takeoff runway corridor `along in [along_lo..=along_hi]`.
#[inline(never)]
pub(crate) fn pad_runway_blocked(
    pad: &LandingPadSpec,
    x: f32,
    z: f32,
    pad_extra: f32,
    along_lo: f32,
    along_hi: f32,
    lat_max: f32,
) -> bool {
    let dx = x - pad.x;
    let dz = z - pad.z;
    if dx.hypot(dz) < pad.radius + pad_extra {
        return true;
    }
    if lat_max <= 0.0 {
        return false;
    }
    let (sy, cy) = pad.yaw.sin_cos();
    let fwd = Vec2::new(-sy, -cy);
    let right = Vec2::new(-fwd.y, fwd.x);
    let rel = Vec2::new(dx, dz);
    let along = rel.dot(fwd);
    let lat = rel.dot(right).abs();
    (along_lo..=along_hi).contains(&along) && lat <= lat_max
}

/// Returns `true` if `p` lies within `margin` of any active `NavGraph` edge segment.
#[inline(never)]
pub(crate) fn nav_edges_blocked(nav: &NavGraph, p: Vec2, margin: f32) -> bool {
    for &(u, v, _) in &nav.edges {
        if let (Some(na), Some(nb)) = (nav.nodes.get(u as usize), nav.nodes.get(v as usize))
            && dist_point_to_segment_2d(
                p,
                Vec2::new(na.pos.x, na.pos.z),
                Vec2::new(nb.pos.x, nb.pos.z),
            ) < margin
        {
            return true;
        }
    }
    false
}

#[inline]
pub(crate) fn aabb_xz_contains(aabb: &Aabb, x: f32, z: f32, pad: f32) -> bool {
    x >= aabb.min.x - pad && x <= aabb.max.x + pad && z >= aabb.min.z - pad && z <= aabb.max.z + pad
}

#[inline]
pub(crate) fn seg_overlaps_aabb(seg_min: Vec3, seg_max: Vec3, aabb: &Aabb) -> bool {
    seg_max.x >= aabb.min.x
        && seg_min.x <= aabb.max.x
        && seg_max.z >= aabb.min.z
        && seg_min.z <= aabb.max.z
        && seg_max.y >= aabb.min.y
        && seg_min.y <= aabb.max.y
}

#[inline]
pub(crate) fn rot_xz(cx: f32, cz: f32, lx: f32, lz: f32, yaw: f32) -> (f32, f32) {
    let (s, c) = yaw.sin_cos();
    (cx + lx * c + lz * s, cz - lx * s + lz * c)
}

/// 4-point terrain Laplacian (`h_center - avg_4_neighbors`) at sample step `d`.
#[inline]
pub(crate) fn terrain_laplacian(map: &MapSpec, x: f32, z: f32, h_center: f32, d: f32) -> f32 {
    let avg = 0.25
        * (map.terrain_height(x + d, z)
            + map.terrain_height(x - d, z)
            + map.terrain_height(x, z + d)
            + map.terrain_height(x, z - d));
    h_center - avg
}

/// Samples center + 4 rotated footprint corners, returning `(h_center, h_min, h_max)`.
#[inline(never)]
pub(crate) fn footprint_height_range(
    map: &MapSpec,
    cx: f32,
    cz: f32,
    yaw: f32,
    hx: f32,
    hz: f32,
) -> (f32, f32, f32) {
    let (s, c) = yaw.sin_cos();
    let hc = map.terrain_height(cx, cz);
    let (mut h_min, mut h_max) = (hc, hc);
    for &(lx, lz) in &[(-hx, -hz), (hx, -hz), (-hx, hz), (hx, hz)] {
        let h = map.terrain_height(cx + lx * c + lz * s, cz - lx * s + lz * c);
        h_min = h_min.min(h);
        h_max = h_max.max(h);
    }
    (hc, h_min, h_max)
}

#[inline]
pub(crate) fn shade_rgb(base: [f32; 3], factor: f32) -> [f32; 4] {
    [
        clamp(base[0] * factor, 0.04, 0.98),
        clamp(base[1] * factor, 0.04, 0.98),
        clamp(base[2] * factor, 0.04, 0.98),
        1.0,
    ]
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn push_vis_cull(
    visuals: &mut Vec<RenderInstance>,
    meta: &mut Vec<VisualCullMeta>,
    mesh: MeshId,
    pos: Vec3,
    rot: Quat,
    scale: Vec3,
    color: [f32; 4],
    material: [f32; 4],
    cull_m: f32,
    overview_m: f32,
    shadow_m: f32,
) {
    visuals.push(RenderInstance::new(
        mesh,
        Mat4::from_scale_rotation_translation(scale, rot, pos),
        color,
        material,
        shadow_m > 0.0,
    ));
    meta.push(VisualCullMeta::new(pos, cull_m, overview_m, shadow_m));
}

// -----------------------------------------------------------------------------
// 2. Shared Architectural Biome Palette
// -----------------------------------------------------------------------------

pub(crate) struct ArchPalette {
    pub wall: [f32; 4],
    pub trim: [f32; 4],
    pub floor: [f32; 4],
    pub glow: [f32; 4],
    pub light_rgb: [f32; 3],
}

/// Shared biome/faction palette used by both `architecture.rs` and `outpost.rs`.
#[inline(never)]
pub(crate) fn arch_palette(
    biome: BiomeId,
    faction: Faction,
    outpost_mode: bool,
    is_ruin: bool,
) -> ArchPalette {
    // Indexed by BiomeId as usize: [RedCanyon, CryoTundra, VolcanicAsh, VerdantHigh, DuskSaltFlat]
    type ArchBaseRow = ([f32; 3], [f32; 3], [f32; 3], [f32; 3]);
    const BASE: [ArchBaseRow; 5] = [
        (
            [0.74, 0.66, 0.56],
            [0.34, 0.33, 0.35],
            [0.44, 0.42, 0.40],
            [1.0, 0.72, 0.34],
        ),
        (
            [0.72, 0.78, 0.84],
            [0.28, 0.34, 0.42],
            [0.40, 0.45, 0.52],
            [0.32, 0.88, 1.0],
        ),
        (
            [0.30, 0.28, 0.30],
            [0.18, 0.16, 0.18],
            [0.24, 0.23, 0.25],
            [1.0, 0.48, 0.14],
        ),
        (
            [0.76, 0.75, 0.70],
            [0.36, 0.39, 0.38],
            [0.48, 0.49, 0.47],
            [0.98, 0.88, 0.54],
        ),
        (
            [0.74, 0.68, 0.66],
            [0.38, 0.26, 0.28],
            [0.46, 0.42, 0.44],
            [1.0, 0.54, 0.34],
        ),
    ];
    let (mut w, t, f, g0) = BASE[biome as usize];
    let glow_rgb = match faction {
        Faction::Vanguard => [0.28, 0.84, 1.0],
        Faction::Dominion => [1.0, 0.38, 0.26],
        Faction::Neutral => g0,
    };
    if is_ruin {
        w = [w[0] * 0.82, w[1] * 0.80, w[2] * 0.78];
    } else if !outpost_mode {
        let shift = match faction {
            Faction::Vanguard => [0.95, 1.00, 1.06],
            Faction::Dominion => [1.02, 0.92, 0.94],
            Faction::Neutral => [1.0, 1.0, 1.0],
        };
        w = [
            clamp(w[0] * shift[0], 0.12, 0.90),
            clamp(w[1] * shift[1], 0.12, 0.90),
            clamp(w[2] * shift[2], 0.12, 0.90),
        ];
    }
    ArchPalette {
        wall: [w[0], w[1], w[2], 1.0],
        trim: [t[0], t[1], t[2], 1.0],
        floor: [f[0], f[1], f[2], 1.0],
        glow: [glow_rgb[0], glow_rgb[1], glow_rgb[2], 1.0],
        light_rgb: glow_rgb,
    }
}

// -----------------------------------------------------------------------------
// 3. Unified Architectural Box Emitter
// -----------------------------------------------------------------------------

pub(crate) const S_WALL: u8 = 0;
pub(crate) const S_TRIM: u8 = 1;
pub(crate) const S_SILL: u8 = 2;
pub(crate) const S_DECK: u8 = 3;
pub(crate) const S_DECOR: u8 = 4;
pub(crate) const S_GLOW: u8 = 5;
pub(crate) const S_SHIELD: u8 = 6;

const STYLE_KINDS: [Option<ArchBoxKind>; 7] = [
    Some(ArchBoxKind::SolidWall),
    Some(ArchBoxKind::SolidWall),
    Some(ArchBoxKind::WindowSlit),
    Some(ArchBoxKind::FloorDeck),
    None,
    None,
    Some(ArchBoxKind::HangarShield),
];

/// Unified architectural cube/AABB emitter shared by `architecture`, `outpost`, and `floorplan`.
pub(crate) struct BoxEmitter<'a> {
    pub arch: &'a mut ArchitectureWorld,
    pub origin: Vec3,
    yaw: f32,
    rot: Quat,
    mats: &'static [[f32; 4]; 7],
    box_start: usize,
    aabb_min: Vec3,
    aabb_max: Vec3,
    shadow_mask: u8,
    is_roofed: bool,
    is_compound: bool,
}

impl<'a> BoxEmitter<'a> {
    pub(crate) fn begin(
        arch: &'a mut ArchitectureWorld,
        origin: Vec3,
        yaw: f32,
        mats: &'static [[f32; 4]; 7],
        shadow_mask: u8,
        is_compound: bool,
    ) -> Self {
        Self {
            box_start: arch.boxes.len(),
            arch,
            origin,
            yaw,
            rot: if yaw == 0.0 {
                Quat::IDENTITY
            } else {
                Quat::from_rotation_y(yaw)
            },
            mats,
            aabb_min: Vec3::splat(f32::INFINITY),
            aabb_max: Vec3::splat(f32::NEG_INFINITY),
            shadow_mask,
            is_roofed: false,
            is_compound,
        }
    }

    #[inline(never)]
    pub(crate) fn emit(&mut self, style: u8, min: [f32; 3], max: [f32; 3], col: &[f32; 4]) {
        let s = (style as usize).min(6);
        let shadow = ((self.shadow_mask >> s) & 1) != 0;
        let bmin = Vec3::from_array(min);
        let bmax = Vec3::from_array(max);
        let scale = bmax - bmin;
        if scale.x <= 1e-4 || scale.y <= 1e-4 || scale.z <= 1e-4 {
            return;
        }
        let lc = (bmin + bmax) * 0.5;
        let wpos = self.origin + self.rot.mul_vec3(lc);

        if let Some(k) = STYLE_KINDS[s] {
            if k == ArchBoxKind::FloorDeck && bmin.y >= 2.0 {
                self.is_roofed = true;
            }
            self.arch.boxes.push(ArchBox {
                min: bmin,
                max: bmax,
                kind: k,
            });
            if self.yaw == 0.0 {
                self.aabb_min = self.aabb_min.min(self.origin + bmin);
                self.aabb_max = self.aabb_max.max(self.origin + bmax);
            } else {
                let (sn, cs) = self.yaw.sin_cos();
                let (ca, sa) = (cs.abs(), sn.abs());
                let half = scale * 0.5;
                let wh = Vec3::new(ca * half.x + sa * half.z, half.y, sa * half.x + ca * half.z);
                self.aabb_min = self.aabb_min.min(wpos - wh);
                self.aabb_max = self.aabb_max.max(wpos + wh);
            }
        }
        if col[3] > 0.01 {
            self.arch.visuals.push(RenderInstance::new(
                MeshId::Cube,
                Mat4::from_scale_rotation_translation(scale, self.rot, wpos),
                *col,
                self.mats[s],
                shadow,
            ));
        }
    }

    #[inline(never)]
    pub(crate) fn emit_rel(
        &mut self,
        style: u8,
        cx: f32,
        cz: f32,
        z_sign: f32,
        b: [f32; 6],
        col: &[f32; 4],
    ) {
        let za = cz + b[2] * z_sign;
        let zb = cz + b[5] * z_sign;
        self.emit(
            style,
            [cx + b[0], b[1], za.min(zb)],
            [cx + b[3], b[4], za.max(zb)],
            col,
        );
    }

    #[inline(never)]
    pub(crate) fn emit_cm_table(
        &mut self,
        cx: f32,
        cz: f32,
        z_sign: f32,
        items: &[(u8, u8, [i16; 6])],
        cols: &[&[f32; 4]],
    ) {
        for &(style, ci, cm) in items {
            let b = [
                cm[0] as f32 * 0.01,
                cm[1] as f32 * 0.01,
                cm[2] as f32 * 0.01,
                cm[3] as f32 * 0.01,
                cm[4] as f32 * 0.01,
                cm[5] as f32 * 0.01,
            ];
            self.emit_rel(style, cx, cz, z_sign, b, cols[ci as usize]);
        }
    }

    #[inline]
    pub(crate) fn light(&mut self, local: [f32; 3], radius: f32, rgb: [f32; 3], intensity: f32) {
        let wp = self.origin + self.rot.mul_vec3(Vec3::from_array(local));
        self.arch
            .lights
            .push(PointLight::new(wp, radius, rgb, intensity));
    }

    #[inline]
    pub(crate) fn nav_pt(&mut self, local: [f32; 3], indoor: bool) -> Option<u16> {
        let wp = self.origin + self.rot.mul_vec3(Vec3::from_array(local));
        self.arch.nav.push_node_pub(wp, None, indoor)
    }

    #[inline]
    pub(crate) fn link(&mut self, a: Option<u16>, b: Option<u16>, weight_scale: f32) {
        if let (Some(ia), Some(ib)) = (a, b) {
            self.arch.nav.push_edge_pub(ia, ib, weight_scale);
        }
    }

    #[inline(never)]
    pub(crate) fn finish(self) {
        let box_len = (self.arch.boxes.len() - self.box_start) as u16;
        if box_len == 0 {
            return;
        }
        self.arch.buildings.push(BuildingInstance {
            origin: self.origin,
            yaw: self.yaw,
            rot: self.rot,
            inv_rot: if self.yaw == 0.0 {
                Quat::IDENTITY
            } else {
                Quat::from_rotation_y(-self.yaw)
            },
            world_aabb: Aabb::new(self.aabb_min, self.aabb_max),
            box_start: self.box_start as u16,
            box_len,
            is_roofed: self.is_roofed,
            is_compound: self.is_compound,
        });
    }
}
