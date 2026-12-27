//! Exact zero-dependency 3D collision primitives: OBB, Sphere, Upright Capsule, Ray, and Swept Sphere.

use crate::math::{Aabb, Quat, Vec3, clamp};
use crate::world::architecture::ray_aabb_with_normal;

/// Penetration contact returned by narrowphase primitive tests.
#[derive(Debug, Clone, Copy)]
pub struct Contact {
    /// Unit outward normal pointing from the obstacle toward the moving body.
    pub normal: Vec3,
    /// Positive penetration depth (`> 0.0`).
    pub depth: f32,
}

/// Oriented Bounding Box defined by world center, local half-extents, and orientation.
#[derive(Debug, Clone, Copy)]
pub struct Obb {
    pub center: Vec3,
    pub half: Vec3,
    pub rot: Quat,
    pub inv_rot: Quat,
}

impl Obb {
    #[inline]
    pub fn from_center_half(center: Vec3, half: Vec3, rot: Quat) -> Self {
        Self {
            center,
            half,
            rot,
            inv_rot: rot.conjugate(),
        }
    }

    #[inline]
    pub fn from_local_min_max(
        origin: Vec3,
        rot: Quat,
        inv_rot: Quat,
        min: Vec3,
        max: Vec3,
    ) -> Self {
        let local_c = (min + max) * 0.5;
        let half = (max - min) * 0.5;
        Self {
            center: origin + rot.mul_vec3(local_c),
            half,
            rot,
            inv_rot,
        }
    }

    /// Tight conservative world-space AABB enclosing this OBB.
    #[inline]
    pub fn world_aabb(&self) -> Aabb {
        let rx = self.rot.mul_vec3(Vec3::X).abs();
        let ry = self.rot.mul_vec3(Vec3::Y).abs();
        let rz = self.rot.mul_vec3(Vec3::Z).abs();
        let ext = rx * self.half.x + ry * self.half.y + rz * self.half.z;
        Aabb::new(self.center - ext, self.center + ext)
    }

    /// Exact Sphere vs OBB contact test.
    #[inline(never)]
    pub fn sphere_contact(&self, sphere_center: Vec3, radius: f32) -> Option<Contact> {
        let lp = self.inv_rot.mul_vec3(sphere_center - self.center);
        let c = local_sphere_box_contact(lp, radius, -self.half, self.half)?;
        Some(Contact {
            normal: self.rot.mul_vec3(c.normal).normalize_or_zero(),
            depth: c.depth,
        })
    }

    /// Exact Upright Capsule (`base` at feet, `height`, `radius`) vs OBB contact test.
    #[inline(never)]
    pub fn capsule_contact(&self, base: Vec3, height: f32, radius: f32) -> Option<Contact> {
        let r = radius.min(height * 0.5);
        let a_w = base + Vec3::new(0.0, r, 0.0);
        let b_w = base + Vec3::new(0.0, (height - r).max(r), 0.0);
        let a = self.inv_rot.mul_vec3(a_w - self.center);
        let b = self.inv_rot.mul_vec3(b_w - self.center);
        let c = local_segment_box_contact(a, b, r, -self.half, self.half)?;
        Some(Contact {
            normal: self.rot.mul_vec3(c.normal).normalize_or_zero(),
            depth: c.depth,
        })
    }

    /// Exact Ray vs OBB intersection returning `(t, outward_world_normal)`.
    #[inline(never)]
    pub fn ray_intersect(&self, origin: Vec3, dir: Vec3, max_t: f32) -> Option<(f32, Vec3)> {
        let lo = self.inv_rot.mul_vec3(origin - self.center);
        let ld = self.inv_rot.mul_vec3(dir);
        let (t, ln) = ray_aabb_with_normal(-self.half, self.half, lo, ld, max_t)?;
        Some((t, self.rot.mul_vec3(ln).normalize_or_zero()))
    }

    /// Conservative Minkowski-inflated Swept Sphere vs OBB test for high-speed CCD.
    #[inline(never)]
    pub fn swept_sphere(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_t: f32,
        radius: f32,
    ) -> Option<(f32, Vec3)> {
        let lo = self.inv_rot.mul_vec3(origin - self.center);
        let ld = self.inv_rot.mul_vec3(dir);
        let ext = self.half + Vec3::splat(radius);
        let (t, ln) = ray_aabb_with_normal(-ext, ext, lo, ld, max_t)?;
        Some((t, self.rot.mul_vec3(ln).normalize_or_zero()))
    }

    /// Swept ray vs asymmetrically inflated OBB (`pad_xz` horizontal, `pad_y` vertical)
    /// for AI infantry & Hover Tank obstacle feelers.
    #[inline(never)]
    pub fn ray_intersect_padded(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_t: f32,
        pad_xz: f32,
        pad_y: f32,
    ) -> Option<(f32, Vec3)> {
        let lo = self.inv_rot.mul_vec3(origin - self.center);
        let ld = self.inv_rot.mul_vec3(dir);
        let ext = self.half + Vec3::new(pad_xz, pad_y, pad_xz);
        let (t, ln) = ray_aabb_with_normal(-ext, ext, lo, ld, max_t)?;
        Some((t, self.rot.mul_vec3(ln).normalize_or_zero()))
    }
}

/// Exact local-space Sphere vs AABB (`[bmin, bmax]`) contact test with minimum-face fallback.
#[inline(never)]
pub fn local_sphere_box_contact(p: Vec3, radius: f32, bmin: Vec3, bmax: Vec3) -> Option<Contact> {
    let cx = clamp(p.x, bmin.x, bmax.x);
    let cy = clamp(p.y, bmin.y, bmax.y);
    let cz = clamp(p.z, bmin.z, bmax.z);
    let d = Vec3::new(p.x - cx, p.y - cy, p.z - cz);
    let d2 = d.length_squared();
    if d2 >= radius * radius {
        return None;
    }
    if d2 > 1e-10 {
        let dist = d2.sqrt();
        return Some(Contact {
            normal: d / dist,
            depth: radius - dist,
        });
    }
    // Sphere center is inside the box: push out along nearest face.
    let faces = [
        (p.x - bmin.x, Vec3::new(-1.0, 0.0, 0.0)),
        (bmax.x - p.x, Vec3::new(1.0, 0.0, 0.0)),
        (p.y - bmin.y, Vec3::new(0.0, -1.0, 0.0)),
        (bmax.y - p.y, Vec3::new(0.0, 1.0, 0.0)),
        (p.z - bmin.z, Vec3::new(0.0, 0.0, -1.0)),
        (bmax.z - p.z, Vec3::new(0.0, 0.0, 1.0)),
    ];
    let mut best_d = f32::INFINITY;
    let mut best_n = Vec3::Y;
    for &(dist, n) in &faces {
        if dist < best_d {
            best_d = dist;
            best_n = n;
        }
    }
    Some(Contact {
        normal: best_n,
        depth: best_d.max(0.0) + radius,
    })
}

/// Exact local-space Capsule Segment `[a, b]` (radius `r`) vs AABB `[bmin, bmax]`.
/// Uses exact closest-point evaluation for exterior overlaps and 6-axis SAT for interior overlaps
/// so thin slabs (ceilings, floors, walls) always separate along the true outward normal.
#[inline(never)]
pub fn local_segment_box_contact(
    a: Vec3,
    b: Vec3,
    r: f32,
    bmin: Vec3,
    bmax: Vec3,
) -> Option<Contact> {
    let d = b - a;
    if d.length_squared() < 1e-8 {
        return local_sphere_box_contact(a, r, bmin, bmax);
    }

    // Collect critical parameter values along [0, 1]: endpoints, midpoint, and slab boundary crossings.
    let mut ts = [0.0f32; 9];
    ts[0] = 0.0;
    ts[1] = 1.0;
    ts[2] = 0.5;
    let axis_pairs = [
        (a.x, d.x, bmin.x, bmax.x),
        (a.y, d.y, bmin.y, bmax.y),
        (a.z, d.z, bmin.z, bmax.z),
    ];
    for (k, &(ak, dk, mnk, mxk)) in axis_pairs.iter().enumerate() {
        if dk.abs() > 1e-6 {
            let inv = 1.0 / dk;
            if let Some(slot) = ts.get_mut(3 + k * 2) {
                *slot = clamp((mnk - ak) * inv, 0.0, 1.0);
            }
            if let Some(slot) = ts.get_mut(4 + k * 2) {
                *slot = clamp((mxk - ak) * inv, 0.0, 1.0);
            }
        }
    }

    let mut best_t = 0.0f32;
    let mut best_d2 = f32::INFINITY;
    for &t in &ts {
        let p = a + d * t;
        let q = Vec3::new(
            clamp(p.x, bmin.x, bmax.x),
            clamp(p.y, bmin.y, bmax.y),
            clamp(p.z, bmin.z, bmax.z),
        );
        let dist2 = (p - q).length_squared();
        if dist2 < best_d2 {
            best_d2 = dist2;
            best_t = t;
        }
    }

    // Check segment-vs-box midpoint on each axis interval to catch diagonal closest approach.
    let p_best = a + d * best_t;
    let q_best = Vec3::new(
        clamp(p_best.x, bmin.x, bmax.x),
        clamp(p_best.y, bmin.y, bmax.y),
        clamp(p_best.z, bmin.z, bmax.z),
    );
    let diff = p_best - q_best;
    let d2 = diff.length_squared();
    if d2 >= r * r {
        return None;
    }
    if d2 > 1e-10 {
        let dist = d2.sqrt();
        return Some(Contact {
            normal: diff / dist,
            depth: r - dist,
        });
    }

    // Segment core entered the box interior: 6-axis SAT using the full capsule segment bounds.
    let seg_min = a.min(b);
    let seg_max = a.max(b);
    let axes = [
        ((seg_max.x + r) - bmin.x, Vec3::new(-1.0, 0.0, 0.0)),
        (bmax.x - (seg_min.x - r), Vec3::new(1.0, 0.0, 0.0)),
        ((seg_max.y + r) - bmin.y, Vec3::new(0.0, -1.0, 0.0)),
        (bmax.y - (seg_min.y - r), Vec3::new(0.0, 1.0, 0.0)),
        ((seg_max.z + r) - bmin.z, Vec3::new(0.0, 0.0, -1.0)),
        (bmax.z - (seg_min.z - r), Vec3::new(0.0, 0.0, 1.0)),
    ];
    let mut best_pen = f32::INFINITY;
    let mut best_n = Vec3::Y;
    for &(pen, n) in &axes {
        if pen <= 0.0 {
            return None;
        }
        if pen < best_pen {
            best_pen = pen;
            best_n = n;
        }
    }
    Some(Contact {
        normal: best_n,
        depth: best_pen,
    })
}

/// Exact Sphere vs Sphere contact test (normal points from `b` toward `a`).
#[inline]
pub fn sphere_sphere_contact(a_pos: Vec3, a_r: f32, b_pos: Vec3, b_r: f32) -> Option<Contact> {
    let d = a_pos - b_pos;
    let sum_r = a_r + b_r;
    let d2 = d.length_squared();
    if d2 >= sum_r * sum_r {
        return None;
    }
    if d2 > 1e-8 {
        let dist = d2.sqrt();
        Some(Contact {
            normal: d / dist,
            depth: sum_r - dist,
        })
    } else {
        Some(Contact {
            normal: Vec3::X,
            depth: sum_r,
        })
    }
}

/// Exact Ray vs Sphere intersection returning `(hit_t, outward_normal)` for `t in [0.0, max_t]`.
#[inline(never)]
pub fn ray_sphere(
    origin: Vec3,
    dir: Vec3,
    max_t: f32,
    center: Vec3,
    radius: f32,
) -> Option<(f32, Vec3)> {
    let oc = origin - center;
    let b = oc.dot(dir);
    let c = oc.length_squared() - radius * radius;
    if c <= 0.0 {
        let n = oc.normalize_or_zero();
        return Some((0.0, if n.length_squared() > 0.5 { n } else { -dir }));
    }
    if b > 0.0 {
        return None;
    }
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }
    let t = -b - disc.sqrt();
    if t < 0.0 || t > max_t {
        return None;
    }
    let hit = origin + dir * t;
    Some((t, (hit - center).normalize_or_zero()))
}
