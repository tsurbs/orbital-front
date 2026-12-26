use core::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub, SubAssign};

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
    clamp(x, 0.0, 1.0)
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
pub fn remap(x: f32, in_min: f32, in_max: f32, out_min: f32, out_max: f32) -> f32 {
    if (in_max - in_min).abs() < 1e-12 {
        return out_min;
    }
    lerp(out_min, out_max, (x - in_min) / (in_max - in_min))
}

#[inline]
pub fn deg_to_rad(deg: f32) -> f32 {
    deg * (PI / 180.0)
}

#[inline]
pub fn rad_to_deg(rad: f32) -> f32 {
    rad * (180.0 / PI)
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };
    pub const ONE: Self = Self { x: 1.0, y: 1.0 };
    pub const X: Self = Self { x: 1.0, y: 0.0 };
    pub const Y: Self = Self { x: 0.0, y: 1.0 };

    #[inline]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    #[inline]
    pub const fn splat(v: f32) -> Self {
        Self { x: v, y: v }
    }

    #[inline]
    pub const fn to_array(self) -> [f32; 2] {
        [self.x, self.y]
    }

    #[inline]
    pub const fn from_array(a: [f32; 2]) -> Self {
        Self { x: a[0], y: a[1] }
    }

    #[inline]
    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y
    }

    #[inline]
    pub fn length_sq(self) -> f32 {
        self.dot(self)
    }

    #[inline]
    pub fn length(self) -> f32 {
        self.length_sq().sqrt()
    }

    #[inline]
    pub fn normalize_or_zero(self) -> Self {
        let len = self.length();
        if len > 1e-6 { self / len } else { Self::ZERO }
    }

    #[inline]
    pub fn lerp(self, rhs: Self, t: f32) -> Self {
        Self::new(lerp(self.x, rhs.x, t), lerp(self.y, rhs.y, t))
    }
}

impl Add for Vec2 {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl Sub for Vec2 {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl Mul<f32> for Vec2 {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs)
    }
}

impl Mul<Vec2> for f32 {
    type Output = Vec2;
    #[inline]
    fn mul(self, rhs: Vec2) -> Vec2 {
        Vec2::new(self * rhs.x, self * rhs.y)
    }
}

impl Div<f32> for Vec2 {
    type Output = Self;
    #[inline]
    fn div(self, rhs: f32) -> Self {
        Self::new(self.x / rhs, self.y / rhs)
    }
}

impl Neg for Vec2 {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y)
    }
}

impl AddAssign for Vec2 {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.x += rhs.x;
        self.y += rhs.y;
    }
}

impl SubAssign for Vec2 {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        self.x -= rhs.x;
        self.y -= rhs.y;
    }
}

impl MulAssign<f32> for Vec2 {
    #[inline]
    fn mul_assign(&mut self, rhs: f32) {
        self.x *= rhs;
        self.y *= rhs;
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    pub const ONE: Self = Self {
        x: 1.0,
        y: 1.0,
        z: 1.0,
    };
    pub const X: Self = Self {
        x: 1.0,
        y: 0.0,
        z: 0.0,
    };
    pub const Y: Self = Self {
        x: 0.0,
        y: 1.0,
        z: 0.0,
    };
    pub const Z: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 1.0,
    };
    pub const NEG_Z: Self = Self {
        x: 0.0,
        y: 0.0,
        z: -1.0,
    };
    pub const UP: Self = Self::Y;
    pub const RIGHT: Self = Self::X;
    pub const FORWARD: Self = Self::NEG_Z;

    #[inline]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    #[inline]
    pub const fn splat(v: f32) -> Self {
        Self { x: v, y: v, z: v }
    }

    #[inline]
    pub const fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }

    #[inline]
    pub const fn from_array(a: [f32; 3]) -> Self {
        Self {
            x: a[0],
            y: a[1],
            z: a[2],
        }
    }

    #[inline]
    pub const fn extend(self, w: f32) -> Vec4 {
        Vec4::new(self.x, self.y, self.z, w)
    }

    #[inline]
    pub const fn xz(self) -> Vec2 {
        Vec2::new(self.x, self.z)
    }

    #[inline]
    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y + self.z * rhs.z
    }

    #[inline]
    pub fn cross(self, rhs: Self) -> Self {
        Self::new(
            self.y * rhs.z - self.z * rhs.y,
            self.z * rhs.x - self.x * rhs.z,
            self.x * rhs.y - self.y * rhs.x,
        )
    }

    #[inline]
    pub fn length_sq(self) -> f32 {
        self.dot(self)
    }

    #[inline]
    pub fn length(self) -> f32 {
        self.length_sq().sqrt()
    }

    #[inline]
    pub fn distance(self, rhs: Self) -> f32 {
        (self - rhs).length()
    }

    #[inline]
    pub fn distance_sq(self, rhs: Self) -> f32 {
        (self - rhs).length_sq()
    }

    #[inline]
    pub fn normalize(self) -> Self {
        let len = self.length();
        debug_assert!(len > 1e-6);
        self / len
    }

    #[inline]
    pub fn normalize_or_zero(self) -> Self {
        let len = self.length();
        if len > 1e-6 { self / len } else { Self::ZERO }
    }

    #[inline]
    pub fn lerp(self, rhs: Self, t: f32) -> Self {
        Self::new(
            lerp(self.x, rhs.x, t),
            lerp(self.y, rhs.y, t),
            lerp(self.z, rhs.z, t),
        )
    }

    #[inline]
    pub fn min(self, rhs: Self) -> Self {
        Self::new(self.x.min(rhs.x), self.y.min(rhs.y), self.z.min(rhs.z))
    }

    #[inline]
    pub fn max(self, rhs: Self) -> Self {
        Self::new(self.x.max(rhs.x), self.y.max(rhs.y), self.z.max(rhs.z))
    }

    #[inline]
    pub fn abs(self) -> Self {
        Self::new(self.x.abs(), self.y.abs(), self.z.abs())
    }

    #[inline]
    pub fn clamp_length(self, max_len: f32) -> Self {
        let len_sq = self.length_sq();
        if len_sq > max_len * max_len && len_sq > 1e-12 {
            self * (max_len / len_sq.sqrt())
        } else {
            self
        }
    }

    #[inline]
    pub fn reflect(self, normal: Self) -> Self {
        self - normal * (2.0 * self.dot(normal))
    }

    #[inline]
    pub fn component_mul(self, rhs: Self) -> Self {
        Self::new(self.x * rhs.x, self.y * rhs.y, self.z * rhs.z)
    }
}

impl Add for Vec3 {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl Sub for Vec3 {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

impl Mul<f32> for Vec3 {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs, self.z * rhs)
    }
}

impl Mul<Vec3> for f32 {
    type Output = Vec3;
    #[inline]
    fn mul(self, rhs: Vec3) -> Vec3 {
        Vec3::new(self * rhs.x, self * rhs.y, self * rhs.z)
    }
}

impl Div<f32> for Vec3 {
    type Output = Self;
    #[inline]
    fn div(self, rhs: f32) -> Self {
        Self::new(self.x / rhs, self.y / rhs, self.z / rhs)
    }
}

impl Neg for Vec3 {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z)
    }
}

impl AddAssign for Vec3 {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.x += rhs.x;
        self.y += rhs.y;
        self.z += rhs.z;
    }
}

impl SubAssign for Vec3 {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        self.x -= rhs.x;
        self.y -= rhs.y;
        self.z -= rhs.z;
    }
}

impl MulAssign<f32> for Vec3 {
    #[inline]
    fn mul_assign(&mut self, rhs: f32) {
        self.x *= rhs;
        self.y *= rhs;
        self.z *= rhs;
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Vec4 {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 0.0,
    };
    pub const ONE: Self = Self {
        x: 1.0,
        y: 1.0,
        z: 1.0,
        w: 1.0,
    };

    #[inline]
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }

    #[inline]
    pub const fn splat(v: f32) -> Self {
        Self {
            x: v,
            y: v,
            z: v,
            w: v,
        }
    }

    #[inline]
    pub const fn to_array(self) -> [f32; 4] {
        [self.x, self.y, self.z, self.w]
    }

    #[inline]
    pub const fn from_array(a: [f32; 4]) -> Self {
        Self {
            x: a[0],
            y: a[1],
            z: a[2],
            w: a[3],
        }
    }

    #[inline]
    pub const fn truncate(self) -> Vec3 {
        Vec3::new(self.x, self.y, self.z)
    }

    #[inline]
    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y + self.z * rhs.z + self.w * rhs.w
    }

    #[inline]
    pub fn lerp(self, rhs: Self, t: f32) -> Self {
        Self::new(
            lerp(self.x, rhs.x, t),
            lerp(self.y, rhs.y, t),
            lerp(self.z, rhs.z, t),
            lerp(self.w, rhs.w, t),
        )
    }
}

impl Add for Vec4 {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self::new(
            self.x + rhs.x,
            self.y + rhs.y,
            self.z + rhs.z,
            self.w + rhs.w,
        )
    }
}

impl Sub for Vec4 {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self::new(
            self.x - rhs.x,
            self.y - rhs.y,
            self.z - rhs.z,
            self.w - rhs.w,
        )
    }
}

impl Mul<f32> for Vec4 {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs, self.z * rhs, self.w * rhs)
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Default for Quat {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Quat {
    pub const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };

    #[inline]
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }

    #[inline(never)]
    pub fn from_axis_angle(axis: Vec3, angle_rad: f32) -> Self {
        let n = axis.normalize_or_zero();
        let half = angle_rad * 0.5;
        let (s, c) = half.sin_cos();
        Self::new(n.x * s, n.y * s, n.z * s, c)
    }

    #[inline]
    pub fn from_rotation_x(angle: f32) -> Self {
        let (s, c) = (angle * 0.5).sin_cos();
        Self::new(s, 0.0, 0.0, c)
    }

    #[inline]
    pub fn from_rotation_y(angle: f32) -> Self {
        let (s, c) = (angle * 0.5).sin_cos();
        Self::new(0.0, s, 0.0, c)
    }

    #[inline]
    pub fn from_rotation_z(angle: f32) -> Self {
        let (s, c) = (angle * 0.5).sin_cos();
        Self::new(0.0, 0.0, s, c)
    }

    /// Intrinsic Y (yaw) -> X (pitch) -> Z (roll) rotation.
    #[inline(never)]
    pub fn from_euler_yxz(yaw: f32, pitch: f32, roll: f32) -> Self {
        Self::from_rotation_y(yaw) * Self::from_rotation_x(pitch) * Self::from_rotation_z(roll)
    }

    /// Builds an orientation quaternion whose local `-Z` axis points along `forward`.
    #[inline(never)]
    pub fn looking_to(forward: Vec3, up: Vec3) -> Self {
        let f = forward.normalize_or_zero();
        if f.length_sq() < 1e-6 {
            return Self::IDENTITY;
        }
        let mut r = f.cross(up);
        if r.length_sq() < 1e-6 {
            let fallback_up = if f.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
            r = f.cross(fallback_up);
        }
        r = r.normalize_or_zero();
        let u = r.cross(f);
        // Basis matrix columns: right = r, up = u, back = -f (since local forward is -Z)
        let b = -f;
        Self::from_rotation_axes(r, u, b)
    }

    #[inline(never)]
    pub fn from_rotation_axes(x_axis: Vec3, y_axis: Vec3, z_axis: Vec3) -> Self {
        let m00 = x_axis.x;
        let m10 = x_axis.y;
        let m20 = x_axis.z;
        let m01 = y_axis.x;
        let m11 = y_axis.y;
        let m21 = y_axis.z;
        let m02 = z_axis.x;
        let m12 = z_axis.y;
        let m22 = z_axis.z;

        let trace = m00 + m11 + m22;
        if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            Self::new((m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s)
        } else if m00 > m11 && m00 > m22 {
            let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
            Self::new(0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s)
        } else if m11 > m22 {
            let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
            Self::new((m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s)
        } else {
            let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
            Self::new((m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s)
        }
        .normalize()
    }

    #[inline]
    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y + self.z * rhs.z + self.w * rhs.w
    }

    #[inline]
    pub fn normalize(self) -> Self {
        let len = self.dot(self).sqrt();
        if len > 1e-6 {
            Self::new(self.x / len, self.y / len, self.z / len, self.w / len)
        } else {
            Self::IDENTITY
        }
    }

    #[inline]
    pub fn conjugate(self) -> Self {
        Self::new(-self.x, -self.y, -self.z, self.w)
    }

    #[inline]
    pub fn inverse(self) -> Self {
        let len_sq = self.dot(self);
        if len_sq > 1e-12 {
            Self::new(
                -self.x / len_sq,
                -self.y / len_sq,
                -self.z / len_sq,
                self.w / len_sq,
            )
        } else {
            Self::IDENTITY
        }
    }

    #[inline(never)]
    pub fn slerp(self, mut rhs: Self, t: f32) -> Self {
        let mut dot = self.dot(rhs);
        if dot < 0.0 {
            dot = -dot;
            rhs = Self::new(-rhs.x, -rhs.y, -rhs.z, -rhs.w);
        }
        if dot > 0.9995 {
            return Self::new(
                lerp(self.x, rhs.x, t),
                lerp(self.y, rhs.y, t),
                lerp(self.z, rhs.z, t),
                lerp(self.w, rhs.w, t),
            )
            .normalize();
        }
        let theta = clamp(dot, -1.0, 1.0).acos();
        let sin_theta = theta.sin();
        let w0 = ((1.0 - t) * theta).sin() / sin_theta;
        let w1 = (t * theta).sin() / sin_theta;
        Self::new(
            self.x * w0 + rhs.x * w1,
            self.y * w0 + rhs.y * w1,
            self.z * w0 + rhs.z * w1,
            self.w * w0 + rhs.w * w1,
        )
    }

    #[inline(never)]
    pub fn mul_vec3(self, v: Vec3) -> Vec3 {
        let qv = Vec3::new(self.x, self.y, self.z);
        let t = qv.cross(v) * 2.0;
        v + t * self.w + qv.cross(t)
    }

    #[inline]
    pub fn forward(self) -> Vec3 {
        self.mul_vec3(Vec3::FORWARD)
    }

    #[inline]
    pub fn right(self) -> Vec3 {
        self.mul_vec3(Vec3::RIGHT)
    }

    #[inline]
    pub fn up(self) -> Vec3 {
        self.mul_vec3(Vec3::UP)
    }

    #[inline]
    pub fn to_mat4(self) -> Mat4 {
        Mat4::from_quat(self)
    }
}

impl Mul<Quat> for Quat {
    type Output = Self;
    #[inline(never)]
    fn mul(self, rhs: Self) -> Self {
        Self::new(
            self.w * rhs.x + self.x * rhs.w + self.y * rhs.z - self.z * rhs.y,
            self.w * rhs.y - self.x * rhs.z + self.y * rhs.w + self.z * rhs.x,
            self.w * rhs.z + self.x * rhs.y - self.y * rhs.x + self.z * rhs.w,
            self.w * rhs.w - self.x * rhs.x - self.y * rhs.y - self.z * rhs.z,
        )
    }
}

impl Mul<Vec3> for Quat {
    type Output = Vec3;
    #[inline]
    fn mul(self, rhs: Vec3) -> Vec3 {
        self.mul_vec3(rhs)
    }
}

/// Column-major 4x4 matrix matching Metal `float4x4` memory layout.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat4 {
    pub cols: [[f32; 4]; 4],
}

impl Default for Mat4 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Mat4 {
    pub const ZERO: Self = Self {
        cols: [[0.0; 4]; 4],
    };
    pub const IDENTITY: Self = Self {
        cols: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };

    #[inline]
    pub const fn from_cols_array_2d(cols: [[f32; 4]; 4]) -> Self {
        Self { cols }
    }

    #[inline]
    pub const fn from_cols(c0: Vec4, c1: Vec4, c2: Vec4, c3: Vec4) -> Self {
        Self {
            cols: [c0.to_array(), c1.to_array(), c2.to_array(), c3.to_array()],
        }
    }

    #[inline]
    pub const fn to_cols_array_2d(self) -> [[f32; 4]; 4] {
        self.cols
    }

    #[inline]
    pub const fn from_translation(t: Vec3) -> Self {
        Self {
            cols: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [t.x, t.y, t.z, 1.0],
            ],
        }
    }

    #[inline]
    pub const fn from_scale(s: Vec3) -> Self {
        Self {
            cols: [
                [s.x, 0.0, 0.0, 0.0],
                [0.0, s.y, 0.0, 0.0],
                [0.0, 0.0, s.z, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[inline(never)]
    pub fn from_rotation_x(angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        Self {
            cols: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, c, s, 0.0],
                [0.0, -s, c, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[inline(never)]
    pub fn from_rotation_y(angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        Self {
            cols: [
                [c, 0.0, -s, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [s, 0.0, c, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[inline(never)]
    pub fn from_rotation_z(angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        Self {
            cols: [
                [c, s, 0.0, 0.0],
                [-s, c, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[inline(never)]
    pub fn from_quat(q: Quat) -> Self {
        let q = q.normalize();
        let x2 = q.x + q.x;
        let y2 = q.y + q.y;
        let z2 = q.z + q.z;
        let xx = q.x * x2;
        let xy = q.x * y2;
        let xz = q.x * z2;
        let yy = q.y * y2;
        let yz = q.y * z2;
        let zz = q.z * z2;
        let wx = q.w * x2;
        let wy = q.w * y2;
        let wz = q.w * z2;

        Self {
            cols: [
                [1.0 - (yy + zz), xy + wz, xz - wy, 0.0],
                [xy - wz, 1.0 - (xx + zz), yz + wx, 0.0],
                [xz + wy, yz - wx, 1.0 - (xx + yy), 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[inline(never)]
    pub fn from_scale_rotation_translation(scale: Vec3, rot: Quat, translation: Vec3) -> Self {
        let r = Self::from_quat(rot);
        Self {
            cols: [
                [
                    r.cols[0][0] * scale.x,
                    r.cols[0][1] * scale.x,
                    r.cols[0][2] * scale.x,
                    0.0,
                ],
                [
                    r.cols[1][0] * scale.y,
                    r.cols[1][1] * scale.y,
                    r.cols[1][2] * scale.y,
                    0.0,
                ],
                [
                    r.cols[2][0] * scale.z,
                    r.cols[2][1] * scale.z,
                    r.cols[2][2] * scale.z,
                    0.0,
                ],
                [translation.x, translation.y, translation.z, 1.0],
            ],
        }
    }

    /// Right-handed camera view matrix looking from `eye` toward `target`.
    #[inline(never)]
    pub fn look_at_rh(eye: Vec3, target: Vec3, up: Vec3) -> Self {
        let f = (target - eye).normalize_or_zero();
        let mut s = f.cross(up);
        if s.length_sq() < 1e-6 {
            let alt_up = if f.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
            s = f.cross(alt_up);
        }
        s = s.normalize_or_zero();
        let u = s.cross(f);

        Self {
            cols: [
                [s.x, u.x, -f.x, 0.0],
                [s.y, u.y, -f.y, 0.0],
                [s.z, u.z, -f.z, 0.0],
                [-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0],
            ],
        }
    }

    /// Right-handed Metal reversed-Z perspective projection (`z_ndc`: near -> 1.0, far -> 0.0).
    #[inline(never)]
    pub fn perspective_rev_z(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Self {
        let f = 1.0 / (fov_y_rad * 0.5).tan();
        let a = near / (far - near);
        let b = (near * far) / (far - near);
        Self {
            cols: [
                [f / aspect, 0.0, 0.0, 0.0],
                [0.0, f, 0.0, 0.0],
                [0.0, 0.0, a, -1.0],
                [0.0, 0.0, b, 0.0],
            ],
        }
    }

    /// Right-handed Metal infinite reversed-Z perspective projection (`near -> 1.0`, `inf -> 0.0`).
    pub fn perspective_rev_z_infinite(fov_y_rad: f32, aspect: f32, near: f32) -> Self {
        let f = 1.0 / (fov_y_rad * 0.5).tan();
        Self {
            cols: [
                [f / aspect, 0.0, 0.0, 0.0],
                [0.0, f, 0.0, 0.0],
                [0.0, 0.0, 0.0, -1.0],
                [0.0, 0.0, near, 0.0],
            ],
        }
    }

    /// Right-handed orthographic projection for Metal NDC depth `[0, 1]` (`near -> 0.0`, `far -> 1.0`).
    pub fn orthographic_rh_zo(
        left: f32,
        right: f32,
        bottom: f32,
        top: f32,
        near: f32,
        far: f32,
    ) -> Self {
        let rl = 1.0 / (right - left);
        let tb = 1.0 / (top - bottom);
        let fn_inv = 1.0 / (far - near);
        Self {
            cols: [
                [2.0 * rl, 0.0, 0.0, 0.0],
                [0.0, 2.0 * tb, 0.0, 0.0],
                [0.0, 0.0, -fn_inv, 0.0],
                [
                    -(right + left) * rl,
                    -(top + bottom) * tb,
                    -near * fn_inv,
                    1.0,
                ],
            ],
        }
    }

    /// Right-handed reversed-Z orthographic projection (`near -> 1.0`, `far -> 0.0`).
    pub fn orthographic_rev_z(
        left: f32,
        right: f32,
        bottom: f32,
        top: f32,
        near: f32,
        far: f32,
    ) -> Self {
        let rl = 1.0 / (right - left);
        let tb = 1.0 / (top - bottom);
        let fn_inv = 1.0 / (far - near);
        Self {
            cols: [
                [2.0 * rl, 0.0, 0.0, 0.0],
                [0.0, 2.0 * tb, 0.0, 0.0],
                [0.0, 0.0, fn_inv, 0.0],
                [
                    -(right + left) * rl,
                    -(top + bottom) * tb,
                    far * fn_inv,
                    1.0,
                ],
            ],
        }
    }

    #[inline(never)]
    pub fn mul_vec4(self, v: Vec4) -> Vec4 {
        let c = self.cols;
        Vec4::new(
            c[0][0] * v.x + c[1][0] * v.y + c[2][0] * v.z + c[3][0] * v.w,
            c[0][1] * v.x + c[1][1] * v.y + c[2][1] * v.z + c[3][1] * v.w,
            c[0][2] * v.x + c[1][2] * v.y + c[2][2] * v.z + c[3][2] * v.w,
            c[0][3] * v.x + c[1][3] * v.y + c[2][3] * v.z + c[3][3] * v.w,
        )
    }

    #[inline(never)]
    pub fn mul_mat4(self, rhs: Self) -> Self {
        let mut out = Self::ZERO;
        for col in 0..4 {
            let v = Vec4::from_array(rhs.cols[col]);
            out.cols[col] = self.mul_vec4(v).to_array();
        }
        out
    }

    #[inline]
    pub fn transform_point3(self, p: Vec3) -> Vec3 {
        self.mul_vec4(p.extend(1.0)).truncate()
    }

    #[inline]
    pub fn transform_vector3(self, v: Vec3) -> Vec3 {
        self.mul_vec4(v.extend(0.0)).truncate()
    }

    #[inline]
    pub fn project_point3(self, p: Vec3) -> Vec3 {
        let r = self.mul_vec4(p.extend(1.0));
        if r.w.abs() > 1e-8 {
            Vec3::new(r.x / r.w, r.y / r.w, r.z / r.w)
        } else {
            Vec3::ZERO
        }
    }

    #[inline]
    pub fn transpose(self) -> Self {
        let c = self.cols;
        Self {
            cols: [
                [c[0][0], c[1][0], c[2][0], c[3][0]],
                [c[0][1], c[1][1], c[2][1], c[3][1]],
                [c[0][2], c[1][2], c[2][2], c[3][2]],
                [c[0][3], c[1][3], c[2][3], c[3][3]],
            ],
        }
    }

    /// General 4x4 matrix inverse via Gauss-Jordan elimination (returns `None` if singular).
    #[inline(never)]
    pub fn inverse(self) -> Option<Self> {
        // Build [M | I] in row-major order for straightforward pivoting
        let mut a = [[0.0f32; 8]; 4];
        for (r, row) in a.iter_mut().enumerate() {
            for (c, col) in self.cols.iter().enumerate() {
                row[c] = col[r];
            }
            row[4 + r] = 1.0;
        }

        for i in 0..4 {
            let mut pivot_row = i;
            let mut max_val = a[i][i].abs();
            for (r, row) in a.iter().enumerate().skip(i + 1) {
                if row[i].abs() > max_val {
                    max_val = row[i].abs();
                    pivot_row = r;
                }
            }
            if max_val < 1e-10 {
                return None;
            }
            if pivot_row != i {
                a.swap(i, pivot_row);
            }
            let inv_diag = 1.0 / a[i][i];
            for val in &mut a[i] {
                *val *= inv_diag;
            }
            for r in 0..4 {
                if r != i {
                    let factor = a[r][i];
                    if factor.abs() > 1e-12 {
                        let pivot_copy = a[i];
                        for (dst, src) in a[r].iter_mut().zip(pivot_copy.iter()) {
                            *dst -= factor * *src;
                        }
                    }
                }
            }
        }

        let mut out = Self::ZERO;
        for (c, col) in out.cols.iter_mut().enumerate() {
            for (r, val) in col.iter_mut().enumerate() {
                *val = a[r][4 + c];
            }
        }
        Some(out)
    }
}

impl Mul<Mat4> for Mat4 {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        self.mul_mat4(rhs)
    }
}

impl Mul<Vec4> for Mat4 {
    type Output = Vec4;
    #[inline]
    fn mul(self, rhs: Vec4) -> Vec4 {
        self.mul_vec4(rhs)
    }
}

/// Projects a world-space point into top-left pixel coordinates `[x, y, ndc_z]`.
/// Returns `None` if the point is behind the camera (`clip.w <= 0`).
#[inline(never)]
pub fn world_to_screen(view_proj: &Mat4, world_pos: Vec3, width: f32, height: f32) -> Option<Vec3> {
    let clip = view_proj.mul_vec4(world_pos.extend(1.0));
    if clip.w <= 1e-4 {
        return None;
    }
    let ndc_x = clip.x / clip.w;
    let ndc_y = clip.y / clip.w;
    let ndc_z = clip.z / clip.w;
    let sx = (ndc_x * 0.5 + 0.5) * width;
    let sy = (0.5 - ndc_y * 0.5) * height;
    Some(Vec3::new(sx, sy, ndc_z))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    #[inline]
    pub const fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }

    #[inline]
    pub const fn from_pos_rot(translation: Vec3, rotation: Quat) -> Self {
        Self {
            translation,
            rotation,
            scale: Vec3::ONE,
        }
    }

    #[inline]
    pub fn to_mat4(self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    #[inline]
    pub fn forward(self) -> Vec3 {
        self.rotation.forward()
    }

    #[inline]
    pub fn right(self) -> Vec3 {
        self.rotation.right()
    }

    #[inline]
    pub fn up(self) -> Vec3 {
        self.rotation.up()
    }

    #[inline]
    pub fn transform_point(self, p: Vec3) -> Vec3 {
        self.rotation.mul_vec3(p.component_mul(self.scale)) + self.translation
    }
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
    pub fn contains_point(self, p: Vec3) -> bool {
        p.x >= self.min.x
            && p.x <= self.max.x
            && p.y >= self.min.y
            && p.y <= self.max.y
            && p.z >= self.min.z
            && p.z <= self.max.z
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

    #[inline]
    pub fn expand_point(self, p: Vec3) -> Self {
        Self {
            min: self.min.min(p),
            max: self.max.max(p),
        }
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

/// Deterministic fast PRNG (`xoshiro256++` seeded via `splitmix64`).
#[derive(Debug, Clone, Copy)]
pub struct Rng {
    s: [u64; 4],
}

impl Rng {
    pub fn from_seed(seed: u64) -> Self {
        let mut z = seed;
        let mut next_sm = || {
            z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut r = z;
            r = (r ^ (r >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            r = (r ^ (r >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            r ^ (r >> 31)
        };
        Self {
            s: [next_sm(), next_sm(), next_sm(), next_sm()],
        }
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let result = self.s[0]
            .wrapping_add(self.s[3])
            .rotate_left(23)
            .wrapping_add(self.s[0]);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }

    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// Uniform float in `[0.0, 1.0)`.
    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) * (1.0 / ((1u64 << 24) as f32))
    }

    #[inline]
    pub fn range_f32(&mut self, min: f32, max: f32) -> f32 {
        lerp(min, max, self.next_f32())
    }

    #[inline]
    pub fn range_usize(&mut self, min: usize, max_exclusive: usize) -> usize {
        if max_exclusive <= min {
            return min;
        }
        min + (self.next_u64() as usize) % (max_exclusive - min)
    }

    #[inline]
    pub fn next_bool(&mut self, probability: f32) -> bool {
        self.next_f32() < probability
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
        let x = Vec3::X;
        let y = Vec3::Y;
        assert_eq!(x.cross(y), Vec3::Z);
        assert!(approx(x.dot(y), 0.0, 1e-6));
        let v = Vec3::new(3.0, 4.0, 0.0);
        assert!(approx(v.length(), 5.0, 1e-6));
        assert!(approx(v.normalize().length(), 1.0, 1e-6));
    }

    #[test]
    fn quat_rotations_and_slerp() {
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
    }

    #[test]
    fn mat4_look_at_and_inverse_roundtrip() {
        let eye = Vec3::new(10.0, 25.0, 40.0);
        let target = Vec3::new(0.0, 5.0, 0.0);
        let view = Mat4::look_at_rh(eye, target, Vec3::UP);
        let target_v = view.transform_point3(target);
        assert!(approx(target_v.x, 0.0, 1e-4));
        assert!(approx(target_v.y, 0.0, 1e-4));
        assert!(target_v.z < 0.0, "target must be in -Z view space");

        let inv = view.inverse().expect("view matrix must be invertible");
        let prod = view * inv;
        for (c, col) in prod.cols.iter().enumerate() {
            for (r, &val) in col.iter().enumerate() {
                let expected = if c == r { 1.0 } else { 0.0 };
                assert!(approx(val, expected, 1e-4));
            }
        }
    }

    #[test]
    fn world_to_screen_center_projects_to_viewport_middle() {
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::UP);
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
