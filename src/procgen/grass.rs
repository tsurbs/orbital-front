//! Procedural lightweight ground-cover flora meshes (PRD 044).
//!
//! All 4 flora meshes share the standard `Vertex` layout and obey strict CCW winding with
//! upward-biased normals (`geo_n.dot(avg_n) > 0`). UV channels carry shader semantics for
//! `detail_id == 16`:
//! - `uv.x`: material accent mask (`< 0.5` = primary foliage/stem/crust, `> 0.75` = blossom petal,
//!   ash/sage tip, or volcanic glowing ember nodule).
//! - `uv.y`: height-normalized wind flex weight (`0.0` = root locked at ground, `1.0` = tip).

use crate::math::Vec3;
use crate::procgen::builder::{MeshBuilder, safe_unit};
use crate::types::MeshData;

pub const GRASS_MESH_COUNT: usize = 4;

#[repr(usize)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrassMeshKind {
    Tuft = 0,
    Flower = 1,
    Scrub = 2,
    Moss = 3,
}

impl GrassMeshKind {
    pub const ALL: [Self; GRASS_MESH_COUNT] = [Self::Tuft, Self::Flower, Self::Scrub, Self::Moss];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Builds all 4 biome-shared ground-cover flora meshes (`Tuft`, `Flower`, `Scrub`, `Moss`).
#[inline(never)]
pub fn build_grass_meshes() -> [MeshData; GRASS_MESH_COUNT] {
    [
        build_grass_tuft(),
        build_ground_flower(),
        build_scrub_tuft(),
        build_ground_moss(),
    ]
}

#[inline]
fn up_biased_normal(p0: Vec3, p1: Vec3, p2: Vec3, up_bias: f32) -> Vec3 {
    let geo = safe_unit((p1 - p0).cross(p2 - p0), Vec3::Y);
    safe_unit(geo * (1.0 - up_bias) + Vec3::Y * up_bias, Vec3::Y)
}

/// Appends one curved 2-segment tapered blade (3 triangles, 5 vertices) anchored at `(rx, rz)`
/// and arching outward along `azimuth` with strict CCW winding (`geo_n.y > 0`).
#[allow(clippy::too_many_arguments)]
fn add_curved_blade(
    mb: &mut MeshBuilder,
    rx: f32,
    rz: f32,
    azimuth: f32,
    base_half_w: f32,
    height: f32,
    reach: f32,
    lateral_bend: f32,
    uv_x_mid: f32,
    uv_x_tip: f32,
    sway_scale: f32,
    root_col: [f32; 4],
    mid_col: [f32; 4],
    tip_col: [f32; 4],
) {
    let (sa, ca) = azimuth.sin_cos();
    let rad = Vec3::new(ca, 0.0, sa);
    let tan = Vec3::new(-sa, 0.0, ca);

    let base = Vec3::new(rx, -0.05, rz);
    let mid = Vec3::new(rx, height * 0.56, rz) + rad * (reach * 0.34) + tan * (lateral_bend * 0.35);
    let tip = Vec3::new(rx, height, rz) + rad * reach + tan * lateral_bend;

    let p0l = base - tan * base_half_w;
    let p0r = base + tan * base_half_w;
    let hw1 = base_half_w * 0.54;
    let p1l = mid - tan * hw1;
    let p1r = mid + tan * hw1;

    let n_low = up_biased_normal(p0l, p0r, p1r, 0.62);
    let n_top = up_biased_normal(p1l, p1r, tip, 0.62);
    let n_mid = safe_unit(n_low + n_top, Vec3::Y);

    let i0l = mb.push_vertex(p0l, n_low, [0.20, 0.0], root_col);
    let i0r = mb.push_vertex(p0r, n_low, [0.20, 0.0], root_col);
    let i1l = mb.push_vertex(p1l, n_mid, [uv_x_mid, 0.56 * sway_scale], mid_col);
    let i1r = mb.push_vertex(p1r, n_mid, [uv_x_mid, 0.56 * sway_scale], mid_col);
    let i2 = mb.push_vertex(tip, n_top, [uv_x_tip, sway_scale], tip_col);

    mb.push_tri_indices(i0l, i0r, i1r);
    mb.push_tri_indices(i0l, i1r, i1l);
    mb.push_tri_indices(i1l, i1r, i2);
}

/// Lush organic meadow grass patch: 12 slender curved blades scattered across a `~1.1 m`
/// footprint (36 tris, 60 verts) so overlapping instances fuse into a natural rolling field.
#[inline(never)]
fn build_grass_tuft() -> MeshData {
    let mut mb = MeshBuilder::with_capacity(60, 108);
    const ROOT: [f32; 4] = [0.54, 0.60, 0.44, 1.0];
    const MID: [f32; 4] = [0.84, 0.90, 0.72, 1.0];
    const TIP: [f32; 4] = [1.0, 1.0, 0.86, 1.0];

    // (rx, rz, azimuth, base_half_w, height, reach, lateral_bend)
    const BLADES: [(f32, f32, f32, f32, f32, f32, f32); 12] = [
        (0.02, -0.03, 0.22, 0.034, 0.74, 0.34, 0.04),
        (-0.08, 0.06, 2.15, 0.032, 0.80, 0.30, -0.05),
        (0.09, 0.07, 4.30, 0.030, 0.64, 0.36, 0.03),
        (0.32, 0.14, 0.68, 0.032, 0.68, 0.38, -0.04),
        (0.24, -0.28, 5.45, 0.030, 0.56, 0.40, 0.05),
        (-0.28, 0.24, 2.65, 0.034, 0.72, 0.34, 0.04),
        (-0.34, -0.16, 3.68, 0.030, 0.58, 0.38, -0.05),
        (0.05, 0.38, 1.48, 0.032, 0.62, 0.36, 0.04),
        (-0.06, -0.36, 4.82, 0.030, 0.66, 0.35, -0.03),
        (0.46, -0.05, 6.08, 0.028, 0.48, 0.36, 0.05),
        (-0.44, 0.08, 3.12, 0.028, 0.52, 0.38, -0.04),
        (0.16, -0.12, 1.18, 0.030, 0.84, 0.24, 0.02),
    ];
    for &(rx, rz, az, hw, h, reach, lat) in &BLADES {
        add_curved_blade(
            &mut mb, rx, rz, az, hw, h, reach, lat, 0.20, 0.20, 1.0, ROOT, MID, TIP,
        );
    }
    mb.build()
}

/// Meadow grass + low clover leaves + 3 slender stems with upturned wildflower blossoms (36 tris).
#[inline(never)]
fn build_ground_flower() -> MeshData {
    let mut mb = MeshBuilder::with_capacity(68, 108);
    const L_ROOT: [f32; 4] = [0.46, 0.62, 0.36, 1.0];
    const L_MID: [f32; 4] = [0.68, 0.84, 0.48, 1.0];
    const L_TIP: [f32; 4] = [0.84, 0.94, 0.58, 1.0];

    // 4 slender companion grass blades + 4 low clover leaves (24 tris)
    const FOLIAGE: [(f32, f32, f32, f32, f32, f32, f32); 8] = [
        (0.24, 0.12, 0.55, 0.030, 0.64, 0.34, 0.95),
        (-0.26, 0.18, 2.55, 0.030, 0.58, 0.36, 0.95),
        (-0.18, -0.26, 4.10, 0.030, 0.62, 0.32, 0.95),
        (0.22, -0.22, 5.55, 0.028, 0.54, 0.34, 0.95),
        (0.06, 0.04, 0.35, 0.062, 0.24, 0.34, 0.38),
        (-0.08, 0.06, 1.95, 0.058, 0.26, 0.32, 0.38),
        (-0.05, -0.07, 3.55, 0.060, 0.22, 0.36, 0.38),
        (0.07, -0.05, 5.10, 0.056, 0.25, 0.32, 0.38),
    ];
    for &(rx, rz, az, hw, h, reach, sway) in &FOLIAGE {
        add_curved_blade(
            &mut mb, rx, rz, az, hw, h, reach, 0.02, 0.20, 0.20, sway, L_ROOT, L_MID, L_TIP,
        );
    }

    // 3 wildflower stems + 3-petal upturned cups (12 tris; uv.x = 0.92 marks blossom petals)
    const FLOWERS: [(f32, f32, f32, f32, f32); 3] = [
        (0.10, 0.04, 0.85, 0.56, 0.16),
        (-0.16, 0.12, 2.95, 0.48, 0.18),
        (0.04, -0.18, 4.85, 0.62, 0.14),
    ];
    const PETAL_IN: [f32; 4] = [0.92, 0.90, 0.86, 1.0];
    const PETAL_OUT: [f32; 4] = [1.0, 1.0, 0.98, 1.0];
    for &(rx, rz, az, h, lean) in &FLOWERS {
        let (sa, ca) = az.sin_cos();
        let rad = Vec3::new(ca, 0.0, sa);
        let tan = Vec3::new(-sa, 0.0, ca);
        let base = Vec3::new(rx, -0.04, rz);
        let top = Vec3::new(rx, h, rz) + rad * lean;

        let s0 = base - tan * 0.020;
        let s1 = base + tan * 0.020;
        let sn = up_biased_normal(s0, s1, top, 0.55);
        let is0 = mb.push_vertex(s0, sn, [0.20, 0.0], L_ROOT);
        let is1 = mb.push_vertex(s1, sn, [0.20, 0.0], L_ROOT);
        let ist = mb.push_vertex(top, sn, [0.20, 0.85], L_MID);
        mb.push_tri_indices(is0, is1, ist);

        for k in 0..3 {
            let pa = az + (k as f32) * (core::f32::consts::TAU / 3.0) + 0.3;
            let (ps, pc) = pa.sin_cos();
            let pr = Vec3::new(pc, 0.0, ps);
            let pt = Vec3::new(-ps, 0.0, pc);
            let c0 = top + Vec3::new(0.0, -0.005, 0.0);
            let p1 = top + pr * 0.046 - pt * 0.028 + Vec3::new(0.0, 0.026, 0.0);
            let p2 = top + pr * 0.046 + pt * 0.028 + Vec3::new(0.0, 0.026, 0.0);
            let pn = up_biased_normal(c0, p2, p1, 0.65);
            let ic = mb.push_vertex(c0, pn, [0.92, 0.90], PETAL_IN);
            let i2 = mb.push_vertex(p2, pn, [0.92, 0.96], PETAL_OUT);
            let i1 = mb.push_vertex(p1, pn, [0.92, 0.96], PETAL_OUT);
            mb.push_tri_indices(ic, i2, i1);
        }
    }
    mb.build()
}

/// Gnarled branching desert scrub / sagebrush / volcanic ash-dusted dead stalks (27 tris).
#[inline(never)]
fn build_scrub_tuft() -> MeshData {
    let mut mb = MeshBuilder::with_capacity(50, 81);
    const WOOD_ROOT: [f32; 4] = [0.38, 0.36, 0.34, 1.0];
    const WOOD_MID: [f32; 4] = [0.70, 0.68, 0.64, 1.0];
    const TIP_ACC: [f32; 4] = [0.98, 0.98, 0.94, 1.0];

    // 7 crooked woody stalks & outer scrub twigs (21 tris)
    const BRANCHES: [(f32, f32, f32, f32, f32, f32, f32); 7] = [
        (0.04, 0.02, 0.25, 0.036, 0.68, 0.54, 0.10),
        (-0.08, 0.06, 1.48, 0.034, 0.56, 0.60, -0.12),
        (-0.06, -0.08, 2.74, 0.038, 0.78, 0.46, 0.09),
        (0.08, -0.06, 4.02, 0.032, 0.50, 0.58, -0.10),
        (0.02, 0.09, 5.26, 0.035, 0.64, 0.50, 0.08),
        (0.22, -0.14, 5.85, 0.030, 0.42, 0.44, -0.08),
        (-0.20, 0.16, 2.10, 0.030, 0.46, 0.42, 0.08),
    ];
    for &(rx, rz, az, hw, h, reach, lat) in &BRANCHES {
        add_curved_blade(
            &mut mb, rx, rz, az, hw, h, reach, lat, 0.25, 0.90, 0.50, WOOD_ROOT, WOOD_MID, TIP_ACC,
        );
    }

    // 3 low splayed leafy/ash-dusted side shoots (6 tris)
    const SHOOTS: [(f32, f32, f32, f32); 3] = [
        (0.90, 0.048, 0.36, 0.48),
        (3.35, 0.050, 0.32, 0.50),
        (5.65, 0.046, 0.38, 0.44),
    ];
    for &(az, hw, h, reach) in &SHOOTS {
        let (sa, ca) = az.sin_cos();
        let rad = Vec3::new(ca, 0.0, sa);
        let tan = Vec3::new(-sa, 0.0, ca);
        let b0 = rad * 0.12 + Vec3::new(0.0, 0.04, 0.0);
        let m = rad * (0.12 + reach * 0.55) + Vec3::new(0.0, h * 0.70, 0.0);
        let tip = rad * (0.12 + reach) + Vec3::new(0.0, h, 0.0);
        let p0 = b0 - tan * hw;
        let p1 = b0 + tan * hw;
        let q0 = m - tan * (hw * 0.7);
        let q1 = m + tan * (hw * 0.7);
        let n = up_biased_normal(p0, p1, q1, 0.62);
        let i0 = mb.push_vertex(p0, n, [0.25, 0.12], WOOD_MID);
        let i1 = mb.push_vertex(p1, n, [0.25, 0.12], WOOD_MID);
        let iq0 = mb.push_vertex(q0, n, [0.90, 0.45], TIP_ACC);
        let iq1 = mb.push_vertex(q1, n, [0.90, 0.45], TIP_ACC);
        let it = mb.push_vertex(tip, n, [0.90, 0.62], TIP_ACC);
        mb.push_tri_indices(i0, i1, iq1);
        mb.push_tri_indices(iq0, iq1, it);
    }
    mb.build()
}

/// Delicate low arctic lichen / volcanic glowing ember-moss sprig cluster (30 tris).
#[inline(never)]
fn build_ground_moss() -> MeshData {
    let mut mb = MeshBuilder::with_capacity(56, 90);
    const BASE_COL: [f32; 4] = [0.58, 0.60, 0.58, 1.0];
    const MID_COL: [f32; 4] = [0.84, 0.86, 0.82, 1.0];
    const TIP_COL: [f32; 4] = [1.0, 1.0, 0.96, 1.0];

    // 2 small softly-rounded 6-sided organic low moss pads hugging terrain (12 tris)
    const PADS: [(f32, f32, f32, f32, f32); 2] = [
        (-0.04, 0.02, 0.34, 0.075, 0.2),
        (0.24, -0.14, 0.26, 0.065, 1.1),
    ];
    for &(cx, cz, rad, h, rot) in &PADS {
        let apex = Vec3::new(cx, h, cz);
        let mut ring = [Vec3::ZERO; 6];
        for (k, slot) in ring.iter_mut().enumerate() {
            let a = rot + (k as f32) * (core::f32::consts::TAU / 6.0);
            let r = rad * if k % 2 == 0 { 1.08 } else { 0.88 };
            *slot = Vec3::new(cx + a.cos() * r, -0.03, cz + a.sin() * r);
        }
        for k in 0..6 {
            let p1 = ring[(k + 1) % 6];
            let p2 = ring[k];
            let n = up_biased_normal(apex, p1, p2, 0.72);
            let ia = mb.push_vertex(apex, n, [0.22, 0.06], MID_COL);
            let i1 = mb.push_vertex(p1, n, [0.20, 0.0], BASE_COL);
            let i2 = mb.push_vertex(p2, n, [0.20, 0.0], BASE_COL);
            mb.push_tri_indices(ia, i1, i2);
        }
    }

    // 6 fine spreading lichen fronds / glowing ember-moss filaments (18 tris; tips uv.x = 0.92)
    const SPRIGS: [(f32, f32, f32, f32, f32, f32); 6] = [
        (0.02, 0.04, 0.40, 0.028, 0.17, 0.16),
        (-0.14, 0.10, 1.65, 0.026, 0.15, 0.18),
        (-0.18, -0.08, 3.05, 0.028, 0.16, 0.17),
        (0.04, -0.16, 4.45, 0.026, 0.14, 0.18),
        (0.22, -0.10, 5.65, 0.028, 0.16, 0.15),
        (0.14, 0.16, 0.95, 0.025, 0.13, 0.16),
    ];
    for &(rx, rz, az, hw, h, reach) in &SPRIGS {
        add_curved_blade(
            &mut mb, rx, rz, az, hw, h, reach, 0.02, 0.35, 0.94, 0.16, BASE_COL, MID_COL, TIP_COL,
        );
    }
    mb.build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_grass_meshes_are_valid_finite_ccw_and_compact() {
        let meshes = build_grass_meshes();
        for (kind, data) in GrassMeshKind::ALL.iter().zip(meshes.iter()) {
            assert!(!data.vertices.is_empty(), "{kind:?} empty verts");
            assert!(!data.indices.is_empty(), "{kind:?} empty indices");
            assert_eq!(data.indices.len() % 3, 0);
            let tris = data.indices.len() / 3;
            assert!(
                tris <= 40,
                "{kind:?} should stay lightweight, got {tris} tris"
            );

            for v in &data.vertices {
                for c in v.position {
                    assert!(c.is_finite());
                }
                let n = Vec3::from_array(v.normal);
                assert!((n.length() - 1.0).abs() < 1e-3, "{kind:?} non-unit normal");
                assert!(v.uv[1] >= 0.0 && v.uv[1] <= 1.01, "{kind:?} bad sway uv.y");
            }

            let vcount = data.vertices.len() as u32;
            for tri in data.indices.as_chunks::<3>().0 {
                let (i0, i1, i2) = (tri[0], tri[1], tri[2]);
                assert!(i0 < vcount && i1 < vcount && i2 < vcount);
                let v0 = &data.vertices[i0 as usize];
                let v1 = &data.vertices[i1 as usize];
                let v2 = &data.vertices[i2 as usize];
                let p0 = Vec3::from_array(v0.position);
                let p1 = Vec3::from_array(v1.position);
                let p2 = Vec3::from_array(v2.position);
                let cross = (p1 - p0).cross(p2 - p0);
                let area = cross.length();
                assert!(area > 1e-6, "{kind:?} degenerate tri area={area}");
                let geo_n = cross / area;
                let avg_n = (Vec3::from_array(v0.normal)
                    + Vec3::from_array(v1.normal)
                    + Vec3::from_array(v2.normal))
                .normalize_or_zero();
                assert!(
                    geo_n.dot(avg_n) > 0.0,
                    "{kind:?} winding disagrees with vertex normals: dot={}",
                    geo_n.dot(avg_n)
                );
            }
        }
    }
}
