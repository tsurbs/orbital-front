use crate::math::{PI, Quat, QuatExt, TAU, Vec2, Vec3, clamp, lerp};
use crate::types::{MeshData, Vertex};

/// Bitflags for `CylSpec` / `PrismYSpec` (`cap0`, `cap1`, `smooth`).
pub const CAP0: u8 = 1;
pub const CAP1: u8 = 2;
pub const SMOOTH: u8 = 4;
pub const CAPS: u8 = CAP0 | CAP1;
pub const CAPS_SMOOTH: u8 = CAP0 | CAP1 | SMOOTH;

/// Compact palette color codes for data-driven mesh tables (`lo = palette id`, `hi = alpha_pct`
/// when non-zero, else `1.0`). Saves 14 bytes per primitive in `.rodata` vs inline `[f32; 4]`.
pub mod pal_id {
    pub const A1: u16 = 0; // ARMOR_PRIMARY
    pub const A2: u16 = 1; // ARMOR_SECONDARY
    pub const TI: u16 = 2; // TITANIUM
    pub const GM: u16 = 3; // GUNMETAL
    pub const CH: u16 = 4; // CHARCOAL
    pub const DR: u16 = 5; // DARK_RECESS
    pub const GL: u16 = 6; // CANOPY_GLASS
    pub const CL: u16 = 7; // CONCRETE_LIGHT
    pub const CM: u16 = 8; // CONCRETE_MID
    pub const CD: u16 = 9; // CONCRETE_DARK
    pub const WL: u16 = 10; // WHITE_LO
    pub const WM: u16 = 11; // WHITE_MID
    pub const WH: u16 = 12; // WHITE_HI
    pub const HW: u16 = 13; // HEARTWOOD
    pub const HC: u16 = 14; // HULL_CHAR
    pub const HS: u16 = 15; // HULL_SCORCH
    pub const HM: u16 = 16; // HULL_METAL
    pub const HD: u16 = 17; // HULL_DARK
    pub const HT: u16 = 18; // HULL_TINT
    pub const CC: u16 = 19; // CHAR_COL
    pub const EMB: u16 = 20; // Wreck ember glow base
    pub const HW2: u16 = 21; // Stump heartwood

    #[inline]
    pub const fn gn(alpha_pct: u8) -> u16 {
        22 | ((alpha_pct as u16) << 8)
    }
    #[inline]
    pub const fn gc(alpha_pct: u8) -> u16 {
        23 | ((alpha_pct as u16) << 8)
    }
    #[inline]
    pub const fn gr(alpha_pct: u8) -> u16 {
        24 | ((alpha_pct as u16) << 8)
    }
    #[inline]
    pub const fn ga(alpha_pct: u8) -> u16 {
        25 | ((alpha_pct as u16) << 8)
    }
    #[inline]
    pub const fn emb(alpha_pct: u8) -> u16 {
        EMB | ((alpha_pct as u16) << 8)
    }

    #[inline(never)]
    pub fn decode(code: u16) -> [f32; 4] {
        const RGBS: [[f32; 3]; 26] = [
            [0.92, 0.94, 0.97], // 0 A1
            [0.74, 0.78, 0.84], // 1 A2
            [0.96, 0.98, 1.00], // 2 TI
            [0.28, 0.31, 0.36], // 3 GM
            [0.18, 0.20, 0.24], // 4 CH
            [0.10, 0.12, 0.15], // 5 DR
            [0.06, 0.12, 0.20], // 6 GL
            [0.64, 0.67, 0.72], // 7 CL
            [0.46, 0.49, 0.54], // 8 CM
            [0.30, 0.33, 0.38], // 9 CD
            [0.68, 0.66, 0.64], // 10 WL
            [0.88, 0.87, 0.85], // 11 WM
            [1.00, 0.99, 0.97], // 12 WH
            [1.00, 0.94, 0.84], // 13 HW
            [0.24, 0.23, 0.24], // 14 HC
            [0.16, 0.15, 0.16], // 15 HS
            [0.36, 0.35, 0.34], // 16 HM
            [0.28, 0.28, 0.30], // 17 HD
            [0.68, 0.68, 0.70], // 18 HT
            [0.15, 0.14, 0.15], // 19 CC
            [1.00, 0.40, 0.11], // 20 EMB
            [1.00, 0.94, 0.82], // 21 HW2
            [0.96, 0.98, 1.00], // 22 glow_neutral
            [0.78, 0.95, 1.00], // 23 glow_cyan
            [1.00, 0.46, 0.40], // 24 glow_crimson
            [1.00, 0.80, 0.42], // 25 glow_amber
        ];
        let rgb = RGBS[(code & 0xFF) as usize];
        let hi = (code >> 8) as u8;
        let a = if hi == 0 { 1.0 } else { (hi as f32) * 0.01 };
        [rgb[0], rgb[1], rgb[2], a]
    }
}

/// Compact table specs for data-driven procedural mesh construction.
pub type BoxSpec = ([f32; 3], [f32; 3], u16);
pub type RotBoxSpec = ([f32; 3], [f32; 3], [f32; 3], u16);
pub type CylSpec = ([f32; 3], [f32; 3], f32, f32, u8, u8, u16);
pub type PrismYSpec = ([f32; 2], f32, f32, f32, f32, u8, f32, u8, u16);
pub type TaperedBoxSpec = ([f32; 3], [f32; 2], [f32; 3], [f32; 2], u16);

/// Shared high-contrast sci-fi vertex color palette.
/// Main faction-tinted armor stays neutral-bright (`~0.85..1.0`) because the Metal shader
/// multiplies `vertex.color.rgb * instance.color.rgb`.
/// Vertices with `alpha < 0.99` emit local HDR bloom `(1.0 - alpha) * 4.0`.
pub mod palette {
    pub const ARMOR_PRIMARY: [f32; 4] = [0.92, 0.94, 0.97, 1.0];
    pub const ARMOR_SECONDARY: [f32; 4] = [0.74, 0.78, 0.84, 1.0];
    pub const TITANIUM: [f32; 4] = [0.96, 0.98, 1.0, 1.0];
    pub const GUNMETAL: [f32; 4] = [0.28, 0.31, 0.36, 1.0];
    pub const CHARCOAL: [f32; 4] = [0.18, 0.20, 0.24, 1.0];
    pub const DARK_RECESS: [f32; 4] = [0.10, 0.12, 0.15, 1.0];
    pub const CANOPY_GLASS: [f32; 4] = [0.06, 0.12, 0.20, 1.0];
    pub const CONCRETE_LIGHT: [f32; 4] = [0.64, 0.67, 0.72, 1.0];
    pub const CONCRETE_MID: [f32; 4] = [0.46, 0.49, 0.54, 1.0];
    pub const CONCRETE_DARK: [f32; 4] = [0.30, 0.33, 0.38, 1.0];

    /// Neutral glowing emitter (adopts instance faction color brightly).
    #[inline]
    pub const fn glow_neutral(alpha: f32) -> [f32; 4] {
        [0.96, 0.98, 1.0, alpha]
    }

    /// Cyan-white ion exhaust glow (works with both neutral and Vanguard tint).
    #[inline]
    pub const fn glow_cyan(alpha: f32) -> [f32; 4] {
        [0.78, 0.95, 1.0, alpha]
    }

    /// Crimson-orange aggressor glow (works with both neutral and Dominion tint).
    #[inline]
    pub const fn glow_crimson(alpha: f32) -> [f32; 4] {
        [1.0, 0.46, 0.40, alpha]
    }

    /// Warm amber tactical accent glow.
    #[inline]
    pub const fn glow_amber(alpha: f32) -> [f32; 4] {
        [1.0, 0.80, 0.42, alpha]
    }
}

/// Procedural 3D mesh builder enforcing right-handed Y-up CCW outward winding and unit normals.
#[derive(Debug, Default)]
pub struct MeshBuilder {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl MeshBuilder {
    pub fn with_capacity(verts: usize, indices: usize) -> Self {
        Self {
            vertices: Vec::with_capacity(verts),
            indices: Vec::with_capacity(indices),
        }
    }

    pub fn build(self) -> MeshData {
        MeshData {
            vertices: self.vertices,
            indices: self.indices,
        }
    }

    #[inline]
    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    #[inline]
    pub fn index_count(&self) -> usize {
        self.indices.len()
    }

    #[inline]
    pub fn mark(&self) -> (usize, usize) {
        (self.vertices.len(), self.indices.len())
    }

    #[inline]
    pub fn push_vertex(&mut self, pos: Vec3, normal: Vec3, uv: [f32; 2], color: [f32; 4]) -> u32 {
        let n = safe_unit(normal, Vec3::Y);
        let idx = self.vertices.len() as u32;
        self.vertices
            .push(Vertex::new(pos.to_array(), n.to_array(), uv, color));
        idx
    }

    #[inline]
    pub fn push_tri_indices(&mut self, a: u32, b: u32, c: u32) {
        self.indices.extend_from_slice(&[a, b, c]);
    }

    /// Adds a single flat-shaded CCW triangle `(p0, p1, p2)`. Skips degenerate zero-area triangles.
    pub fn add_tri_flat(&mut self, p0: Vec3, p1: Vec3, p2: Vec3, color: [f32; 4]) {
        let cross = (p1 - p0).cross(p2 - p0);
        let len = cross.length();
        if len < 1e-8 {
            return;
        }
        let n = cross / len;
        let i0 = self.push_vertex(p0, n, [0.0, 0.0], color);
        let i1 = self.push_vertex(p1, n, [1.0, 0.0], color);
        let i2 = self.push_vertex(p2, n, [0.5, 1.0], color);
        self.push_tri_indices(i0, i1, i2);
    }

    /// Adds a flat-shaded CCW quad `(p0, p1, p2, p3)` split into `(0, 1, 2)` and `(0, 2, 3)`.
    pub fn add_quad_flat(&mut self, p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, color: [f32; 4]) {
        let n1 = (p1 - p0).cross(p2 - p0);
        let n2 = (p2 - p0).cross(p3 - p0);
        let combined = n1 + n2;
        if combined.length_squared() < 1e-14 {
            return;
        }
        let n = combined.normalize();
        let i0 = self.push_vertex(p0, n, [0.0, 0.0], color);
        let i1 = self.push_vertex(p1, n, [1.0, 0.0], color);
        let i2 = self.push_vertex(p2, n, [1.0, 1.0], color);
        let i3 = self.push_vertex(p3, n, [0.0, 1.0], color);
        if n1.length_squared() > 1e-14 {
            self.push_tri_indices(i0, i1, i2);
        }
        if n2.length_squared() > 1e-14 {
            self.push_tri_indices(i0, i2, i3);
        }
    }

    /// Mirrors vertices `[start_vert..]` and triangles `[start_idx..]` across the `X = 0` plane,
    /// flipping triangle winding `(i0, i2, i1)` so mirrored geometry stays strictly CCW outward.
    pub fn mirror_range_x(&mut self, start_vert: usize, start_idx: usize) {
        let end_vert = self.vertices.len();
        let end_idx = self.indices.len();
        let offset = (end_vert - start_vert) as u32;
        let base = start_vert as u32;

        self.vertices.reserve(end_vert - start_vert);
        for i in start_vert..end_vert {
            let mut v = self.vertices[i];
            v.position[0] = -v.position[0];
            v.normal[0] = -v.normal[0];
            self.vertices.push(v);
        }

        self.indices.reserve(end_idx - start_idx);
        let mut idx = start_idx;
        while idx + 2 < end_idx {
            let a = self.indices[idx];
            let b = self.indices[idx + 1];
            let c = self.indices[idx + 2];
            debug_assert!(a >= base && b >= base && c >= base);
            self.indices
                .extend_from_slice(&[a + offset, c + offset, b + offset]);
            idx += 3;
        }
    }

    /// Transforms vertices `[start_vert..]` in-place by `rot` and `translation`.
    pub fn transform_range(&mut self, start_vert: usize, rot: Quat, translation: Vec3) {
        for v in &mut self.vertices[start_vert..] {
            let p = rot.mul_vec3(Vec3::from_array(v.position)) + translation;
            let n = safe_unit(rot.mul_vec3(Vec3::from_array(v.normal)), Vec3::Y);
            v.position = p.to_array();
            v.normal = n.to_array();
        }
    }

    /// Recomputes area-weighted smooth unit normals for vertices `[start_vert..]` using
    /// triangles in `[start_idx..]`. Useful after organic non-uniform mesh deformation.
    pub fn recompute_smooth_normals(&mut self, start_vert: usize, start_idx: usize) {
        let count = self.vertices.len().saturating_sub(start_vert);
        if count == 0 {
            return;
        }
        let mut accum = vec![Vec3::ZERO; count];
        for tri in self.indices[start_idx..].as_chunks::<3>().0 {
            let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if i0 < start_vert || i1 < start_vert || i2 < start_vert {
                continue;
            }
            let p0 = Vec3::from_array(self.vertices[i0].position);
            let p1 = Vec3::from_array(self.vertices[i1].position);
            let p2 = Vec3::from_array(self.vertices[i2].position);
            let fnm = (p1 - p0).cross(p2 - p0);
            accum[i0 - start_vert] += fnm;
            accum[i1 - start_vert] += fnm;
            accum[i2 - start_vert] += fnm;
        }
        for (offset, acc) in accum.into_iter().enumerate() {
            let v = &mut self.vertices[start_vert + offset];
            let fallback = Vec3::from_array(v.normal);
            v.normal = safe_unit(acc, fallback).to_array();
        }
    }

    /// Adds an axis-aligned box centered at `center` with full dimensions `size`.
    pub fn add_box(&mut self, center: Vec3, size: Vec3, color: [f32; 4]) {
        self.add_box_rot(center, size, Quat::IDENTITY, color);
    }

    /// Adds an oriented box centered at `center` with full dimensions `size` and rotation `rot`.
    pub fn add_box_rot(&mut self, center: Vec3, size: Vec3, rot: Quat, color: [f32; 4]) {
        let h = size * 0.5;
        let corners = [
            Vec3::new(-h.x, -h.y, h.z),  // 0: -X -Y +Z
            Vec3::new(h.x, -h.y, h.z),   // 1: +X -Y +Z
            Vec3::new(h.x, h.y, h.z),    // 2: +X +Y +Z
            Vec3::new(-h.x, h.y, h.z),   // 3: -X +Y +Z
            Vec3::new(-h.x, -h.y, -h.z), // 4: -X -Y -Z
            Vec3::new(h.x, -h.y, -h.z),  // 5: +X -Y -Z
            Vec3::new(h.x, h.y, -h.z),   // 6: +X +Y -Z
            Vec3::new(-h.x, h.y, -h.z),  // 7: -X +Y -Z
        ];
        let xf = |v: Vec3| rot.mul_vec3(v) + center;
        let faces: [(Vec3, [usize; 4]); 6] = [
            (Vec3::Z, [0, 1, 2, 3]),                   // +Z back
            (Vec3::NEG_Z, [5, 4, 7, 6]),               // -Z front
            (Vec3::X, [1, 5, 6, 2]),                   // +X right
            (Vec3::new(-1.0, 0.0, 0.0), [4, 0, 3, 7]), // -X left
            (Vec3::Y, [3, 2, 6, 7]),                   // +Y top
            (Vec3::new(0.0, -1.0, 0.0), [4, 5, 1, 0]),
        ];
        let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        for (local_n, idx_arr) in faces {
            let n = safe_unit(rot.mul_vec3(local_n), Vec3::Y);
            let base = self.vertices.len() as u32;
            for (ci, uv) in idx_arr.into_iter().zip(uvs) {
                self.push_vertex(xf(corners[ci]), n, uv, color);
            }
            self.indices
                .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    /// Adds a frustum / tapered rectangular prism defined by two 4-corner quads along `-Z` -> `+Z`
    /// (front quad at `z_front`, back quad at `z_back`, with `z_front < z_back`).
    /// Each ring is `[bottom_left(-X,-Y), bottom_right(+X,-Y), top_right(+X,+Y), top_left(-X,+Y)]`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_tapered_box(
        &mut self,
        center_front: Vec3,
        size_front: Vec2,
        center_back: Vec3,
        size_back: Vec2,
        color: [f32; 4],
    ) {
        let f_hw = size_front.x * 0.5;
        let f_hh = size_front.y * 0.5;
        let b_hw = size_back.x * 0.5;
        let b_hh = size_back.y * 0.5;

        let f = [
            center_front + Vec3::new(-f_hw, -f_hh, 0.0), // 0: -X -Y
            center_front + Vec3::new(f_hw, -f_hh, 0.0),  // 1: +X -Y
            center_front + Vec3::new(f_hw, f_hh, 0.0),   // 2: +X +Y
            center_front + Vec3::new(-f_hw, f_hh, 0.0),  // 3: -X +Y
        ];
        let b = [
            center_back + Vec3::new(-b_hw, -b_hh, 0.0), // 0: -X -Y
            center_back + Vec3::new(b_hw, -b_hh, 0.0),  // 1: +X -Y
            center_back + Vec3::new(b_hw, b_hh, 0.0),   // 2: +X +Y
            center_back + Vec3::new(-b_hw, b_hh, 0.0),  // 3: -X +Y
        ];
        self.add_quad_frustum(f, b, true, true, color);
    }

    /// Connects two 4-corner rings `f` (at smaller Z / forward) and `b` (at larger Z / aft),
    /// each ordered `[-X,-Y], [+X,-Y], [+X,+Y], [-X,+Y]` with guaranteed CCW outward faces.
    pub fn add_quad_frustum(
        &mut self,
        f: [Vec3; 4],
        b: [Vec3; 4],
        cap_front: bool,
        cap_back: bool,
        color: [f32; 4],
    ) {
        // Front face (-Z outward): viewed from -Z, +X is left, -X is right -> [f1, f0, f3, f2]
        if cap_front {
            self.add_quad_flat(f[1], f[0], f[3], f[2], color);
        }
        // Back face (+Z outward): viewed from +Z, -X is left, +X is right -> [b0, b1, b2, b3]
        if cap_back {
            self.add_quad_flat(b[0], b[1], b[2], b[3], color);
        }
        // Right face (+X outward): [b1, f1, f2, b2]
        self.add_quad_flat(b[1], f[1], f[2], b[2], color);
        // Left face (-X outward): [f0, b0, b3, f3]
        self.add_quad_flat(f[0], b[0], b[3], f[3], color);
        // Top face (+Y outward): [b3, b2, f2, f3]
        self.add_quad_flat(b[3], b[2], f[2], f[3], color);
        // Bottom face (-Y outward): [f0, f1, b1, b0]
        self.add_quad_flat(f[0], f[1], b[1], b[0], color);
    }

    /// Lofts a sequence of closed polygon rings along an axis (typically front `-Z` to back `+Z`
    /// or bottom `-Y` to top `+Y`).
    ///
    /// Ring points must wind **CCW when viewed from the LAST ring looking toward the FIRST ring**
    /// (so e.g. for rings stepping from `-Z` to `+Z`, each ring winds CCW in the XY plane viewed from `+Z`:
    /// `angle = 0..TAU` using `(cos(a), sin(a))`!).
    ///
    /// Let's verify: for ring `r0` at `z=-1`, `r1` at `z=+1`:
    /// `a = r0[i]`, `b = r0[i+1]`, `c = r1[i+1]`, `d = r1[i]`.
    /// At `angle=0` (`+X`): `r0[i]=(1,0,-1)`, `r0[i+1]=(1, eps, -1)`, `r1[i]=(1, 0, +1)`.
    /// `(d - a) = (0, 0, +2)`, `(b - a) = (0, +eps, 0)`.
    /// `(b - a) x (d - a) = (+Y) x (+Z) = +X` (OUTWARD)!
    /// So quad `(a, b, c, d)` = `(r0[i], r0[i+1], r1[i+1], r1[i])` is strictly CCW outward!
    pub fn add_loft_rings(
        &mut self,
        rings: &[Vec<Vec3>],
        cap_start: bool,
        cap_end: bool,
        color: [f32; 4],
    ) {
        if rings.len() < 2 {
            return;
        }
        let n = rings[0].len();
        if n < 3 {
            return;
        }
        for r in 0..rings.len() - 1 {
            let r0 = &rings[r];
            let r1 = &rings[r + 1];
            debug_assert_eq!(r0.len(), n);
            debug_assert_eq!(r1.len(), n);
            for i in 0..n {
                let next = (i + 1) % n;
                self.add_quad_flat(r0[i], r0[next], r1[next], r1[i], color);
            }
        }
        if cap_start {
            let r0 = &rings[0];
            let center = r0.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / (n as f32);
            // Start cap faces opposite to ring progression -> reverse ring winding
            for i in 0..n {
                let next = (i + 1) % n;
                self.add_tri_flat(center, r0[next], r0[i], color);
            }
        }
        if cap_end {
            let r_last = &rings[rings.len() - 1];
            let center = r_last.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / (n as f32);
            // End cap faces along ring progression -> forward ring winding
            for i in 0..n {
                let next = (i + 1) % n;
                self.add_tri_flat(center, r_last[i], r_last[next], color);
            }
        }
    }

    /// Builds a clean cylinder, tapered frustum, or cone between arbitrary 3D endpoints `p0 -> p1`.
    /// Supports `r0 == 0.0` or `r1 == 0.0` cleanly (creating exact slanted cone apex normals with
    /// zero degenerate triangles!).
    #[allow(clippy::too_many_arguments)]
    pub fn add_cylinder_between(
        &mut self,
        p0: Vec3,
        p1: Vec3,
        r0: f32,
        r1: f32,
        sides: usize,
        cap0: bool,
        cap1: bool,
        smooth: bool,
        color: [f32; 4],
    ) {
        let axis = p1 - p0;
        let len = axis.length();
        if len < 1e-6 || sides < 3 || (r0 <= 1e-6 && r1 <= 1e-6) {
            return;
        }
        let dir = axis / len;
        let (tangent, bitangent) = orthonormal_basis(dir);
        // Basis `(tangent, bitangent, dir)` is right-handed (`tangent x bitangent == dir`),
        // so `angle` stepping `0..TAU` along `cos(a)*tangent + sin(a)*bitangent` winds CCW
        // when viewed from `p1` looking toward `p0`!
        let slope = (r0 - r1) / len;

        let side_dir = |angle: f32| -> Vec3 {
            let (s, c) = angle.sin_cos();
            tangent * c + bitangent * s
        };

        let side_normal = |angle: f32| -> Vec3 {
            let radial = side_dir(angle);
            safe_unit(radial + dir * slope, radial)
        };

        if r1 <= 1e-6 {
            // Cone tapering to apex at `p1`
            for i in 0..sides {
                let a0 = (i as f32 / sides as f32) * TAU;
                let a1 = ((i + 1) as f32 / sides as f32) * TAU;
                let a_mid = 0.5 * (a0 + a1);
                let v0 = p0 + side_dir(a0) * r0;
                let v1 = p0 + side_dir(a1) * r0;
                let (n0, n1, na) = if smooth {
                    (side_normal(a0), side_normal(a1), side_normal(a_mid))
                } else {
                    let fnm = safe_unit((v1 - v0).cross(p1 - v0), side_normal(a_mid));
                    (fnm, fnm, fnm)
                };
                let u0 = i as f32 / sides as f32;
                let u1 = (i + 1) as f32 / sides as f32;
                let i0 = self.push_vertex(v0, n0, [u0, 0.0], color);
                let i1 = self.push_vertex(v1, n1, [u1, 0.0], color);
                let ia = self.push_vertex(p1, na, [0.5 * (u0 + u1), 1.0], color);
                self.push_tri_indices(i0, i1, ia);
            }
        } else if r0 <= 1e-6 {
            // Inverted cone starting at apex `p0` expanding to `p1`
            for i in 0..sides {
                let a0 = (i as f32 / sides as f32) * TAU;
                let a1 = ((i + 1) as f32 / sides as f32) * TAU;
                let a_mid = 0.5 * (a0 + a1);
                let v0 = p1 + side_dir(a0) * r1;
                let v1 = p1 + side_dir(a1) * r1;
                let (n0, n1, na) = if smooth {
                    (side_normal(a0), side_normal(a1), side_normal(a_mid))
                } else {
                    let fnm = safe_unit((v0 - p0).cross(v1 - p0), side_normal(a_mid));
                    (fnm, fnm, fnm)
                };
                let u0 = i as f32 / sides as f32;
                let u1 = (i + 1) as f32 / sides as f32;
                let ia = self.push_vertex(p0, na, [0.5 * (u0 + u1), 0.0], color);
                let i1 = self.push_vertex(v1, n1, [u1, 1.0], color);
                let i0 = self.push_vertex(v0, n0, [u0, 1.0], color);
                // Check winding: `(v1 - p0) x (v0 - p0)` points inward; `(v0 - p0) x (v1 - p0)`?
                // At a0=0 (+T), a1=eps (+B), dir=+D: v0=D+T, v1=D+T+eps*B.
                // (v1-p0) - (v0-p0) = eps*B. (v0-p0) x (v1-p0) = (D+T) x (eps*B) = eps*(-T + D) wait:
                // D x B = -T! T x B = +D! Wait: (v1 - p0) x (v0 - p0) = (D+T+eps*B) x (D+T) = eps*B x (D+T) = eps*(+T - D)!
                // YES! (i_apex, i1, i0) has normal (+T - D), pointing OUTWARD radially!
                self.push_tri_indices(ia, i1, i0);
            }
        } else if smooth {
            let base = self.vertices.len() as u32;
            for i in 0..=sides {
                let u = i as f32 / sides as f32;
                let a = u * TAU;
                let radial = side_dir(a);
                let n = side_normal(a);
                self.push_vertex(p0 + radial * r0, n, [u, 0.0], color);
                self.push_vertex(p1 + radial * r1, n, [u, 1.0], color);
            }
            for i in 0..sides as u32 {
                let b0 = base + i * 2;
                let t0 = b0 + 1;
                let b1 = b0 + 2;
                let t1 = b0 + 3;
                // (b0, b1, t1) and (b0, t1, t0) -> outward CCW!
                self.push_tri_indices(b0, b1, t1);
                self.push_tri_indices(b0, t1, t0);
            }
        } else {
            for i in 0..sides {
                let a0 = (i as f32 / sides as f32) * TAU;
                let a1 = ((i + 1) as f32 / sides as f32) * TAU;
                let b0 = p0 + side_dir(a0) * r0;
                let b1 = p0 + side_dir(a1) * r0;
                let t1 = p1 + side_dir(a1) * r1;
                let t0 = p1 + side_dir(a0) * r1;
                self.add_quad_flat(b0, b1, t1, t0, color);
            }
        }

        for &(enabled, center, r, normal, flip) in
            &[(cap0, p0, r0, -dir, true), (cap1, p1, r1, dir, false)]
        {
            if !enabled || r <= 1e-6 {
                continue;
            }
            let c_idx = self.push_vertex(center, normal, [0.5, 0.5], color);
            let ring_start = self.vertices.len() as u32;
            for i in 0..sides {
                let a = (i as f32 / sides as f32) * TAU;
                let (s, c) = a.sin_cos();
                let pos = center + (tangent * c + bitangent * s) * r;
                self.push_vertex(pos, normal, [0.5 + 0.5 * c, 0.5 + 0.5 * s], color);
            }
            for i in 0..sides as u32 {
                let next = (i + 1) % (sides as u32);
                if flip {
                    self.push_tri_indices(c_idx, ring_start + next, ring_start + i);
                } else {
                    self.push_tri_indices(c_idx, ring_start + i, ring_start + next);
                }
            }
        }
    }

    #[inline(never)]
    pub fn add_boxes(&mut self, specs: &[BoxSpec]) {
        for &(pos, size, col) in specs {
            self.add_box(
                Vec3::from_array(pos),
                Vec3::from_array(size),
                pal_id::decode(col),
            );
        }
    }

    #[inline(never)]
    pub fn add_rot_boxes(&mut self, specs: &[RotBoxSpec]) {
        for &(pos, size, euler, col) in specs {
            let rot = Quat::from_euler_yxz(euler[0], euler[1], euler[2]);
            self.add_box_rot(
                Vec3::from_array(pos),
                Vec3::from_array(size),
                rot,
                pal_id::decode(col),
            );
        }
    }

    #[inline(never)]
    pub fn add_cylinders(&mut self, specs: &[CylSpec]) {
        for &(p0, p1, r0, r1, sides, flags, col) in specs {
            self.add_cylinder_between(
                Vec3::from_array(p0),
                Vec3::from_array(p1),
                r0,
                r1,
                sides as usize,
                (flags & CAP0) != 0,
                (flags & CAP1) != 0,
                (flags & SMOOTH) != 0,
                pal_id::decode(col),
            );
        }
    }

    #[inline(never)]
    pub fn add_prisms_y(&mut self, specs: &[PrismYSpec]) {
        for &(xz, y0, y1, r0, r1, sides, yaw, flags, col) in specs {
            self.add_prism_y(
                Vec2::from_array(xz),
                y0,
                y1,
                r0,
                r1,
                sides as usize,
                yaw,
                (flags & CAP0) != 0,
                (flags & CAP1) != 0,
                (flags & SMOOTH) != 0,
                pal_id::decode(col),
            );
        }
    }

    #[inline(never)]
    pub fn add_tapered_boxes(&mut self, specs: &[TaperedBoxSpec]) {
        for &(c0, s0, c1, s1, col) in specs {
            self.add_tapered_box(
                Vec3::from_array(c0),
                Vec2::from_array(s0),
                Vec3::from_array(c1),
                Vec2::from_array(s1),
                pal_id::decode(col),
            );
        }
    }

    /// Lofts a static slice of chamfered octagonal rings `[cx, cy, z, hw, hh, bx, by]` without
    /// per-call heap ring allocations.
    #[inline(never)]
    pub fn add_bevel_loft(&mut self, rings: &[[f32; 7]], cap0: bool, cap1: bool, col: [f32; 4]) {
        let built: Vec<Vec<Vec3>> = rings
            .iter()
            .map(|r| xy_bevel_rect_ring(r[0], r[1], r[2], r[3], r[4], r[5], r[6]))
            .collect();
        self.add_loft_rings(&built, cap0, cap1, col);
    }

    /// Convenience vertical prism/cylinder centered on `(x, z)` from `y0` to `y1`,
    /// with optional yaw rotation around `+Y` (useful for aligning octagonal structures!).
    #[allow(clippy::too_many_arguments)]
    pub fn add_prism_y(
        &mut self,
        xz: Vec2,
        y0: f32,
        y1: f32,
        r0: f32,
        r1: f32,
        sides: usize,
        yaw_offset: f32,
        cap0: bool,
        cap1: bool,
        smooth: bool,
        color: [f32; 4],
    ) {
        let start = self.vertex_count();
        self.add_cylinder_between(
            Vec3::new(0.0, y0, 0.0),
            Vec3::new(0.0, y1, 0.0),
            r0,
            r1,
            sides,
            cap0,
            cap1,
            smooth,
            color,
        );
        self.transform_range(
            start,
            Quat::from_rotation_y(yaw_offset),
            Vec3::new(xz.x, 0.0, xz.y),
        );
    }

    /// Adds a torus centered at `center`, lying in the plane perpendicular to `axis`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_torus(
        &mut self,
        center: Vec3,
        axis: Vec3,
        major_r: f32,
        minor_r: f32,
        seg_major: usize,
        seg_minor: usize,
        color: [f32; 4],
    ) {
        if seg_major < 3 || seg_minor < 3 || major_r <= 1e-6 || minor_r <= 1e-6 {
            return;
        }
        let dir = safe_unit(axis, Vec3::Y);
        let (t_ax, b_ax) = orthonormal_basis(dir);
        let base = self.vertices.len() as u32;
        let stride = (seg_minor + 1) as u32;

        for i in 0..=seg_major {
            let u = i as f32 / seg_major as f32;
            let theta = u * TAU;
            let (st, ct) = theta.sin_cos();
            let radial = t_ax * ct + b_ax * st;
            let ring_center = center + radial * major_r;

            for j in 0..=seg_minor {
                let v = j as f32 / seg_minor as f32;
                let phi = v * TAU;
                let (sp, cp) = phi.sin_cos();
                let normal = safe_unit(radial * cp + dir * sp, radial);
                let pos = ring_center + normal * minor_r;
                self.push_vertex(pos, normal, [u, v], color);
            }
        }

        // Verify winding:
        // dP/dtheta = tangent_theta (along -st*t + ct*b = dir x radial)
        // dP/dphi   = minor_r * (-sp*radial + cp*dir)
        // At theta=0 (radial=+T, tangent_theta=+B), phi=0 (normal=+T, dP/dphi=+D):
        // dP/dtheta x dP/dphi = (+B) x (+D) = +T (OUTWARD)!
        // Wait: (t_ax, b_ax, dir) is RH -> b_ax x dir = +t_ax! YES!
        // So triangle (i,j) -> (i+1,j) -> (i+1,j+1) has `(P(i+1,j) - P(i,j)) x (P(i+1,j+1) - P(i,j))`
        // = dP/dtheta x (dP/dtheta + dP/dphi) = dP/dtheta x dP/dphi = OUTWARD!
        for i in 0..seg_major as u32 {
            for j in 0..seg_minor as u32 {
                let a = base + i * stride + j;
                let b = base + (i + 1) * stride + j;
                let c = base + (i + 1) * stride + (j + 1);
                let d = base + i * stride + (j + 1);
                self.push_tri_indices(a, b, c);
                self.push_tri_indices(a, c, d);
            }
        }
    }

    /// Adds a UV sphere (or upper hemisphere if `hemisphere == true`) with custom color callback.
    /// Guarantees smooth unit outward normals and exact CCW winding (avoiding polar degeneracy!).
    pub fn add_uv_sphere<F>(
        &mut self,
        center: Vec3,
        radius: f32,
        lon_segs: usize,
        lat_segs: usize,
        hemisphere: bool,
        mut color_fn: F,
    ) where
        F: FnMut(Vec3) -> [f32; 4],
    {
        if lon_segs < 3 || lat_segs < 2 || radius <= 1e-6 {
            return;
        }
        let max_phi = if hemisphere { PI * 0.5 } else { PI };
        let base = self.vertices.len() as u32;
        let stride = (lon_segs + 1) as u32;

        for lat in 0..=lat_segs {
            let v = lat as f32 / lat_segs as f32;
            let phi = v * max_phi; // 0 = north pole (+Y), PI = south pole (-Y)
            let (sp, cp) = phi.sin_cos();
            for lon in 0..=lon_segs {
                let u = lon as f32 / lon_segs as f32;
                let theta = u * TAU;
                let (st, ct) = theta.sin_cos();
                // Right-handed sphere parameterization:
                // dir = (sp * ct, cp, sp * st)
                // dP/dphi   = (cp * ct, -sp, cp * st)  (points south)
                // dP/dtheta = (-sp * st, 0, sp * ct)   (points +Z at theta=0, i.e., clockwise from +Y)
                // Check cross product: (dP/dtheta) x (dP/dphi) at theta=0, phi=pi/2:
                // dP/dtheta = (0, 0, +1), dP/dphi = (0, -1, 0)
                // (+Z) x (-Y) = (+X) = OUTWARD!
                // Therefore (lat, lon) -> (lat, lon+1) -> (lat+1, lon+1) is CCW outward!
                let dir = Vec3::new(sp * ct, cp, sp * st);
                let pos = center + dir * radius;
                let col = color_fn(dir);
                self.push_vertex(pos, dir, [u, v], col);
            }
        }

        for lat in 0..lat_segs as u32 {
            let is_north_cap = lat == 0;
            let is_south_cap = !hemisphere && lat == (lat_segs as u32 - 1);
            for lon in 0..lon_segs as u32 {
                let a = base + lat * stride + lon;
                let b = a + 1;
                let c = base + (lat + 1) * stride + lon;
                let d = c + 1;

                // At north pole (a == b positionally), only triangle (a, d, c) has non-zero area!
                // Wait: let's verify winding of (a, d, c):
                // a is north pole (0,1,0); c is (lat=1, lon=0) = (+s, c, 0); d is (lat=1, lon=1) = (+s, c, +eps).
                // (d - a) x (c - a) = (s, c-1, +eps) x (s, c-1, 0) = (-(c-1)*eps, +s*eps, 0) = (+(1-c)*eps, +s*eps, 0) = OUTWARD (+X, +Y)!
                // Wait! Let's also check middle quad (a, b, d) and (a, d, c):
                // For middle quad: a=(lat,lon), b=(lat,lon+1), c=(lat+1,lon), d=(lat+1,lon+1).
                // (b - a) = +dtheta, (d - a) = +dtheta + dphi -> (b - a) x (d - a) = dtheta x dphi = OUTWARD!
                // (d - a) x (c - a) = (dtheta + dphi) x dphi = dtheta x dphi = OUTWARD!
                if !is_north_cap {
                    self.push_tri_indices(a, b, d);
                }
                if !is_south_cap {
                    self.push_tri_indices(a, d, c);
                }
            }
        }
    }

    /// Generates an icosphere subdivided `subdivisions` times (`0..=3`), optionally displaced
    /// and colored per unit sphere direction.
    /// When `smooth == false`, emits crisp hard-faceted triangles with exact geometric face normals.
    pub fn add_icosphere<D, C>(
        &mut self,
        center: Vec3,
        radius: f32,
        subdivisions: usize,
        smooth: bool,
        mut displace_fn: D,
        mut color_fn: C,
    ) where
        D: FnMut(Vec3) -> f32,
        C: FnMut(Vec3, f32) -> [f32; 4],
    {
        let t = (1.0 + 5.0_f32.sqrt()) * 0.5;
        let mut dirs: Vec<Vec3> = vec![
            Vec3::new(-1.0, t, 0.0),
            Vec3::new(1.0, t, 0.0),
            Vec3::new(-1.0, -t, 0.0),
            Vec3::new(1.0, -t, 0.0),
            Vec3::new(0.0, -1.0, t),
            Vec3::new(0.0, 1.0, t),
            Vec3::new(0.0, -1.0, -t),
            Vec3::new(0.0, 1.0, -t),
            Vec3::new(t, 0.0, -1.0),
            Vec3::new(t, 0.0, 1.0),
            Vec3::new(-t, 0.0, -1.0),
            Vec3::new(-t, 0.0, 1.0),
        ]
        .into_iter()
        .map(Vec3::normalize)
        .collect();

        let mut tris: Vec<[usize; 3]> = vec![
            [0, 11, 5],
            [0, 5, 1],
            [0, 1, 7],
            [0, 7, 10],
            [0, 10, 11],
            [1, 5, 9],
            [5, 11, 4],
            [11, 10, 2],
            [10, 7, 6],
            [7, 1, 8],
            [3, 9, 4],
            [3, 4, 2],
            [3, 2, 6],
            [3, 6, 8],
            [3, 8, 9],
            [4, 9, 5],
            [2, 4, 11],
            [6, 2, 10],
            [8, 6, 7],
            [9, 8, 1],
        ];

        // Subdivide triangles cleanly (deduplicating midpoint vertices)
        for _ in 0..subdivisions {
            let mut midpoints: Vec<(usize, usize, usize)> = Vec::new();
            let mut next_tris = Vec::with_capacity(tris.len() * 4);
            let mut get_mid = |a: usize, b: usize, dirs: &mut Vec<Vec3>| -> usize {
                let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                for &(e0, e1, idx) in &midpoints {
                    if e0 == lo && e1 == hi {
                        return idx;
                    }
                }
                let idx = dirs.len();
                let mid = (dirs[lo] + dirs[hi]).normalize();
                dirs.push(mid);
                midpoints.push((lo, hi, idx));
                idx
            };

            for [a, b, c] in tris {
                let ab = get_mid(a, b, &mut dirs);
                let bc = get_mid(b, c, &mut dirs);
                let ca = get_mid(c, a, &mut dirs);
                next_tris.push([a, ab, ca]);
                next_tris.push([b, bc, ab]);
                next_tris.push([c, ca, bc]);
                next_tris.push([ab, bc, ca]);
            }
            tris = next_tris;
        }

        // Compute displaced positions and colors
        let mut radii = Vec::with_capacity(dirs.len());
        let mut positions = Vec::with_capacity(dirs.len());
        let mut colors = Vec::with_capacity(dirs.len());
        for &d in &dirs {
            let r_mul = displace_fn(d).max(0.05);
            radii.push(r_mul);
            positions.push(center + d * (radius * r_mul));
            colors.push(color_fn(d, r_mul));
        }

        if smooth {
            // Compute area-weighted smooth vertex normals from displaced triangles
            let mut accum = vec![Vec3::ZERO; dirs.len()];
            for &[a, b, c] in &tris {
                let fnm = (positions[b] - positions[a]).cross(positions[c] - positions[a]);
                accum[a] += fnm;
                accum[b] += fnm;
                accum[c] += fnm;
            }
            let base = self.vertices.len() as u32;
            for i in 0..dirs.len() {
                let d = dirs[i];
                let n = safe_unit(accum[i], d);
                let uv = [0.5 + d.z.atan2(d.x) / TAU, 0.5 - d.y.asin() / PI];
                self.push_vertex(positions[i], n, uv, colors[i]);
            }
            for [a, b, c] in tris {
                self.push_tri_indices(base + a as u32, base + b as u32, base + c as u32);
            }
        } else {
            for [a, b, c] in tris {
                let p0 = positions[a];
                let p1 = positions[b];
                let p2 = positions[c];
                let cross = (p1 - p0).cross(p2 - p0);
                let len = cross.length();
                if len < 1e-8 {
                    continue;
                }
                let n = cross / len;
                let i0 = self.push_vertex(p0, n, [0.0, 0.0], colors[a]);
                let i1 = self.push_vertex(p1, n, [1.0, 0.0], colors[b]);
                let i2 = self.push_vertex(p2, n, [0.5, 1.0], colors[c]);
                self.push_tri_indices(i0, i1, i2);
            }
        }
    }
}

/// Builds a right-handed orthonormal basis `(tangent, bitangent)` perpendicular to unit vector `dir`,
/// such that `tangent.cross(bitangent) == dir`.
#[inline]
pub fn orthonormal_basis(dir: Vec3) -> (Vec3, Vec3) {
    let up = if dir.y.abs() < 0.92 { Vec3::Y } else { Vec3::X };
    let tangent = up.cross(dir).normalize();
    let bitangent = dir.cross(tangent).normalize();
    (tangent, bitangent)
}

#[inline]
pub fn safe_unit(v: Vec3, fallback: Vec3) -> Vec3 {
    let len_sq = v.length_squared();
    if len_sq.is_finite() && len_sq > 1e-12 {
        v / len_sq.sqrt()
    } else {
        fallback
    }
}

#[inline]
pub fn lerp_color(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let t = clamp(t, 0.0, 1.0);
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
        lerp(a[3], b[3], t),
    ]
}

/// Helper to build a chamfered 8-vertex octagonal hull ring in the XY plane at `z`,
/// winding CCW when viewed from `+Z` (compatible with `add_loft_rings` moving `-Z -> +Z`).
#[allow(clippy::too_many_arguments)]
pub fn xy_bevel_rect_ring(
    cx: f32,
    cy: f32,
    z: f32,
    half_w: f32,
    half_h: f32,
    bevel_x: f32,
    bevel_y: f32,
) -> Vec<Vec3> {
    let bx = bevel_x.min(half_w * 0.9);
    let by = bevel_y.min(half_h * 0.9);
    vec![
        Vec3::new(cx + half_w, cy - (half_h - by), z),
        Vec3::new(cx + half_w, cy + (half_h - by), z),
        Vec3::new(cx + (half_w - bx), cy + half_h, z),
        Vec3::new(cx - (half_w - bx), cy + half_h, z),
        Vec3::new(cx - half_w, cy + (half_h - by), z),
        Vec3::new(cx - half_w, cy - (half_h - by), z),
        Vec3::new(cx - (half_w - bx), cy - half_h, z),
        Vec3::new(cx + (half_w - bx), cy - half_h, z),
    ]
}
