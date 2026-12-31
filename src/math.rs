pub use glam::{EulerRot, Mat3, Mat4, Quat, Vec2, Vec3, Vec3Swizzles, Vec4};

pub const PI: f32 = core::f32::consts::PI;
pub const TAU: f32 = core::f32::consts::TAU;
pub const FRAC_PI_2: f32 = core::f32::consts::FRAC_PI_2;

#[inline]
pub fn clamp(x: f32, min: f32, max: f32) -> f32 {
    if x < min {
        min
    } else if x > max {
        max
    } else {
        x
    }
}

#[inline]
pub fn saturate(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-12 {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = saturate((x - edge0) / (edge1 - edge0));
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn deg_to_rad(deg: f32) -> f32 {
    deg.to_radians()
}

/// Domain-specific orientation helpers for right-handed `-Z`-forward game entities.
pub trait QuatExt: Sized {
    /// Intrinsic Y (yaw) -> X (pitch) -> Z (roll) rotation.
    fn from_euler_yxz(yaw: f32, pitch: f32, roll: f32) -> Self;
    /// Builds an orientation quaternion whose local `-Z` axis points along `forward`.
    fn looking_to(forward: Vec3, up: Vec3) -> Self;
    fn forward(self) -> Vec3;
    fn right(self) -> Vec3;
    fn up(self) -> Vec3;
}

impl QuatExt for Quat {
    #[inline]
    fn from_euler_yxz(yaw: f32, pitch: f32, roll: f32) -> Self {
        Self::from_euler(EulerRot::YXZ, yaw, pitch, roll)
    }

    #[inline(never)]
    fn looking_to(forward: Vec3, up: Vec3) -> Self {
        let f = forward.normalize_or_zero();
        if f.length_squared() < 1e-6 {
            return Self::IDENTITY;
        }
        let mut r = f.cross(up);
        if r.length_squared() < 1e-6 {
            let fallback_up = if f.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
            r = f.cross(fallback_up);
        }
        r = r.normalize_or_zero();
        let u = r.cross(f);
        Self::from_mat3(&Mat3::from_cols(r, u, -f)).normalize()
    }

    #[inline]
    fn forward(self) -> Vec3 {
        self * Vec3::NEG_Z
    }

    #[inline]
    fn right(self) -> Vec3 {
        self * Vec3::X
    }

    #[inline]
    fn up(self) -> Vec3 {
        self * Vec3::Y
    }
}

/// Right-handed view & projection helpers on `glam::Mat4` for both Metal (`[0, 1]` NDC Z)
/// and OpenGL / WebGL2 (`[-1, 1]` NDC Z).
pub trait Mat4Ext: Sized {
    fn look_at_rh(eye: Vec3, target: Vec3, up: Vec3) -> Self;
    fn perspective_rev_z(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Self;
    fn perspective_rev_z_infinite(fov_y_rad: f32, aspect: f32, near: f32) -> Self;
    fn perspective_rh_gl(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Self;
    fn orthographic_rh_zo(
        left: f32,
        right: f32,
        bottom: f32,
        top: f32,
        near: f32,
        far: f32,
    ) -> Self;
    fn orthographic_rh_gl(
        left: f32,
        right: f32,
        bottom: f32,
        top: f32,
        near: f32,
        far: f32,
    ) -> Self;
}

impl Mat4Ext for Mat4 {
    #[inline(never)]
    fn look_at_rh(eye: Vec3, target: Vec3, up: Vec3) -> Self {
        let f = (target - eye).normalize_or_zero();
        if f.length_squared() < 1e-6 {
            return Self::from_translation(-eye);
        }
        let u = if f.cross(up).length_squared() < 1e-6 {
            if f.y.abs() > 0.9 { Vec3::X } else { Vec3::Y }
        } else {
            up.normalize_or_zero()
        };
        glam::camera::rh::view::look_to_mat4(eye, f, u)
    }

    #[inline]
    fn perspective_rev_z(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Self {
        glam::camera::rh::proj::directx::perspective(fov_y_rad, aspect, far, near)
    }

    #[inline]
    fn perspective_rev_z_infinite(fov_y_rad: f32, aspect: f32, near: f32) -> Self {
        glam::camera::rh::proj::directx::perspective_infinite_reverse(fov_y_rad, aspect, near)
    }

    #[inline]
    fn perspective_rh_gl(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Self {
        glam::camera::rh::proj::opengl::perspective(fov_y_rad, aspect, near, far)
    }

    #[inline]
    fn orthographic_rh_zo(
        left: f32,
        right: f32,
        bottom: f32,
        top: f32,
        near: f32,
        far: f32,
    ) -> Self {
        glam::camera::rh::proj::directx::orthographic(left, right, bottom, top, near, far)
    }

    #[inline]
    fn orthographic_rh_gl(
        left: f32,
        right: f32,
        bottom: f32,
        top: f32,
        near: f32,
        far: f32,
    ) -> Self {
        glam::camera::rh::proj::opengl::orthographic(left, right, bottom, top, near, far)
    }
}

/// Projects a world-space point into top-left pixel coordinates `[x, y, ndc_z]`.
/// Returns `None` if the point is behind the camera (`clip.w <= 0`).
#[inline(never)]
pub fn world_to_screen(view_proj: &Mat4, world_pos: Vec3, width: f32, height: f32) -> Option<Vec3> {
    let clip = *view_proj * world_pos.extend(1.0);
    if clip.w <= 1e-4 {
        return None;
    }
    let inv_w = 1.0 / clip.w;
    let sx = (clip.x * inv_w * 0.5 + 0.5) * width;
    let sy = (0.5 - clip.y * inv_w * 0.5) * height;
    Some(Vec3::new(sx, sy, clip.z * inv_w))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    #[inline]
    pub const fn new(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    #[inline]
    pub fn from_center_half_extents(center: Vec3, half: Vec3) -> Self {
        Self {
            min: center - half,
            max: center + half,
        }
    }

    #[inline]
    pub fn center(self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    #[inline]
    pub fn half_extents(self) -> Vec3 {
        (self.max - self.min) * 0.5
    }

    #[inline]
    pub fn intersects(self, other: Self) -> bool {
        self.min.x <= other.max.x
            && self.max.x >= other.min.x
            && self.min.y <= other.max.y
            && self.max.y >= other.min.y
            && self.min.z <= other.max.z
            && self.max.z >= other.min.z
    }

    /// Slab ray-AABB intersection; returns nearest `t` in `[0, max_t]`.
    pub fn ray_intersect(self, origin: Vec3, dir: Vec3, max_t: f32) -> Option<f32> {
        let mut tmin = 0.0f32;
        let mut tmax = max_t;
        let orig = origin.to_array();
        let d = dir.to_array();
        let bmin = self.min.to_array();
        let bmax = self.max.to_array();

        for i in 0..3 {
            if d[i].abs() < 1e-8 {
                if orig[i] < bmin[i] || orig[i] > bmax[i] {
                    return None;
                }
            } else {
                let inv = 1.0 / d[i];
                let mut t1 = (bmin[i] - orig[i]) * inv;
                let mut t2 = (bmax[i] - orig[i]) * inv;
                if t1 > t2 {
                    core::mem::swap(&mut t1, &mut t2);
                }
                tmin = tmin.max(t1);
                tmax = tmax.min(t2);
                if tmin > tmax {
                    return None;
                }
            }
        }
        Some(tmin)
    }
}

/// Deterministic fast PRNG backed by `fastrand::Rng` (Wyrand).
#[derive(Debug, Clone)]
pub struct Rng(fastrand::Rng);

impl Rng {
    #[inline]
    pub fn from_seed(seed: u64) -> Self {
        Self(fastrand::Rng::with_seed(seed))
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.0.u64(..)
    }

    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        self.0.u32(..)
    }

    /// Uniform float in `[0.0, 1.0)`.
    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        self.0.f32()
    }

    #[inline]
    pub fn range_f32(&mut self, min: f32, max: f32) -> f32 {
        lerp(min, max, self.0.f32())
    }

    #[inline]
    pub fn range_usize(&mut self, min: usize, max_exclusive: usize) -> usize {
        if max_exclusive <= min {
            return min;
        }
        self.0.usize(min..max_exclusive)
    }

    #[inline]
    pub fn next_bool(&mut self, probability: f32) -> bool {
        self.0.f32() < probability
    }

    pub fn unit_vec3(&mut self) -> Vec3 {
        let z = self.range_f32(-1.0, 1.0);
        let theta = self.range_f32(0.0, TAU);
        let r = (1.0 - z * z).max(0.0).sqrt();
        Vec3::new(r * theta.cos(), z, r * theta.sin())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn scalar_helpers_behave_correctly() {
        assert!(approx(lerp(10.0, 20.0, 0.25), 12.5, 1e-6));
        assert!(approx(clamp(-5.0, 0.0, 1.0), 0.0, 1e-6));
        assert!(approx(clamp(5.0, 0.0, 1.0), 1.0, 1e-6));
        assert!(approx(smoothstep(0.0, 1.0, 0.0), 0.0, 1e-6));
        assert!(approx(smoothstep(0.0, 1.0, 0.5), 0.5, 1e-6));
        assert!(approx(smoothstep(0.0, 1.0, 1.0), 1.0, 1e-6));
    }

    #[test]
    fn vec3_dot_cross_normalize() {
        assert_eq!(Vec3::X.cross(Vec3::Y), Vec3::Z);
        assert!(approx(Vec3::X.dot(Vec3::Y), 0.0, 1e-6));
        let v = Vec3::new(3.0, 4.0, 0.0);
        assert!(approx(v.length(), 5.0, 1e-6));
        assert!(approx(v.normalize().length(), 1.0, 1e-6));
    }

    #[test]
    fn quat_rotations_euler_looking_to_and_slerp() {
        let q = Quat::from_axis_angle(Vec3::Y, FRAC_PI_2);
        let rotated = q * Vec3::Z;
        assert!(approx(rotated.x, 1.0, 1e-5));
        assert!(approx(rotated.y, 0.0, 1e-5));
        assert!(approx(rotated.z, 0.0, 1e-5));

        let mid = Quat::IDENTITY.slerp(q, 0.5);
        let r_mid = mid * Vec3::Z;
        let inv_sqrt2 = core::f32::consts::FRAC_1_SQRT_2;
        assert!(approx(r_mid.x, inv_sqrt2, 1e-5));
        assert!(approx(r_mid.z, inv_sqrt2, 1e-5));

        let yxz = Quat::from_euler_yxz(0.4, -0.25, 0.15);
        let manual =
            Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.25) * Quat::from_rotation_z(0.15);
        assert!(yxz.dot(manual).abs() > 0.9999);

        let dir = Vec3::new(0.6, 0.2, -0.77).normalize();
        let look = Quat::looking_to(dir, Vec3::Y);
        assert!((look.forward() - dir).length() < 1e-5);
    }

    #[test]
    fn mat4_perspective_rev_z_maps_near_to_one_and_far_to_zero() {
        let near = 0.5;
        let far = 10_000.0;
        let proj = Mat4::perspective_rev_z(deg_to_rad(60.0), 16.0 / 9.0, near, far);
        let p_near = proj.project_point3(Vec3::new(0.0, 0.0, -near));
        let p_far = proj.project_point3(Vec3::new(0.0, 0.0, -far));
        let p_mid = proj.project_point3(Vec3::new(0.0, 0.0, -50.0));
        assert!(approx(p_near.z, 1.0, 1e-5), "near z = {}", p_near.z);
        assert!(approx(p_far.z, 0.0, 1e-5), "far z = {}", p_far.z);
        assert!(p_mid.z > 0.0 && p_mid.z < 1.0);

        let inf = Mat4::perspective_rev_z_infinite(deg_to_rad(60.0), 16.0 / 9.0, near);
        assert!(approx(
            inf.project_point3(Vec3::new(0.0, 0.0, -near)).z,
            1.0,
            1e-5
        ));
        assert!(inf.project_point3(Vec3::new(0.0, 0.0, -1000.0)).z < 0.001);

        let gl_p = Mat4::perspective_rh_gl(deg_to_rad(60.0), 16.0 / 9.0, near, far);
        assert!(approx(
            gl_p.project_point3(Vec3::new(0.0, 0.0, -near)).z,
            -1.0,
            1e-5
        ));
        assert!(approx(
            gl_p.project_point3(Vec3::new(0.0, 0.0, -far)).z,
            1.0,
            1e-5
        ));
        let gl_o = Mat4::orthographic_rh_gl(-10.0, 10.0, -10.0, 10.0, 1.0, 101.0);
        assert!(approx(
            gl_o.project_point3(Vec3::new(0.0, 0.0, -1.0)).z,
            -1.0,
            1e-5
        ));
        assert!(approx(
            gl_o.project_point3(Vec3::new(0.0, 0.0, -101.0)).z,
            1.0,
            1e-5
        ));
    }

    #[test]
    fn mat4_look_at_and_inverse_roundtrip() {
        let eye = Vec3::new(10.0, 25.0, 40.0);
        let target = Vec3::new(0.0, 5.0, 0.0);
        let view = Mat4::look_at_rh(eye, target, Vec3::Y);
        let target_v = view.transform_point3(target);
        assert!(approx(target_v.x, 0.0, 1e-4));
        assert!(approx(target_v.y, 0.0, 1e-4));
        assert!(target_v.z < 0.0, "target must be in -Z view space");

        let prod = (view * view.inverse()).to_cols_array_2d();
        for (c, col) in prod.iter().enumerate() {
            for (r, &val) in col.iter().enumerate() {
                assert!(approx(val, if c == r { 1.0 } else { 0.0 }, 1e-4));
            }
        }
    }

    #[test]
    fn world_to_screen_center_projects_to_viewport_middle() {
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::perspective_rev_z(deg_to_rad(60.0), 1280.0 / 720.0, 0.25, 5000.0);
        let vp = proj * view;

        let sp = world_to_screen(&vp, Vec3::ZERO, 1280.0, 720.0).expect("in front of camera");
        assert!(approx(sp.x, 640.0, 1e-3));
        assert!(approx(sp.y, 360.0, 1e-3));
        assert!(world_to_screen(&vp, Vec3::new(0.0, 0.0, 20.0), 1280.0, 720.0).is_none());
    }

    #[test]
    fn aabb_ray_intersection_works() {
        let box_a = Aabb::from_center_half_extents(Vec3::new(0.0, 0.0, -10.0), Vec3::splat(2.0));
        let hit = box_a.ray_intersect(Vec3::ZERO, Vec3::NEG_Z, 100.0);
        assert!(approx(hit.expect("must hit"), 8.0, 1e-4));
        assert!(box_a.ray_intersect(Vec3::ZERO, Vec3::Z, 100.0).is_none());
    }

    #[test]
    fn rng_is_deterministic_and_bounded() {
        let mut a = Rng::from_seed(1337);
        let mut b = Rng::from_seed(1337);
        for _ in 0..64 {
            assert_eq!(a.next_u64(), b.next_u64());
            let f = a.next_f32();
            assert!((0.0..1.0).contains(&f));
            let _ = b.next_f32();
        }
    }
}
