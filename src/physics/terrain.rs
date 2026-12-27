//! Exact rendered-mesh barycentric terrain heightfield collider shared with `procgen/terrain.rs`.

use crate::math::{Vec3, clamp};
use crate::terrain_math::MapSpec;

/// Shared inner battlefield grid constants matching `src/procgen/terrain.rs` bit-for-bit.
pub const TERRAIN_INNER_HALF: f32 = 1300.0;
pub const TERRAIN_INNER_CELLS: usize = 160;
pub const TERRAIN_GRID_STRIDE: usize = TERRAIN_INNER_CELLS + 1;
pub const TERRAIN_CELL_STEP: f32 = (TERRAIN_INNER_HALF * 2.0) / (TERRAIN_INNER_CELLS as f32);

/// Pre-baked `161 x 161` terrain height grid providing O(1) exact rendered-triangle height,
/// exact triangle face normal, multi-point chassis footprints, and swept terrain raycasts.
#[derive(Debug, Clone)]
pub struct TerrainCollider {
    heights: Vec<f32>,
}

/// Multi-point footprint query result for infantry capsules or oriented Hover Tank hulls.
#[derive(Debug, Clone, Copy)]
pub struct FootprintSample {
    /// Exact terrain height directly beneath `(center.x, center.z)`.
    pub center_y: f32,
    /// Maximum terrain height across center + perimeter ring / chassis corners.
    pub max_y: f32,
    /// Average terrain height across the perimeter ring / chassis corners.
    pub avg_y: f32,
    /// Exact terrain normal at the center point.
    pub center_normal: Vec3,
    /// Steepest (minimum `y`) normal sampled across the footprint.
    pub steepest_normal: Vec3,
    /// Terrain height at the steepest sample point.
    pub steepest_y: f32,
    /// Chassis-aligned hover pitch & roll derived from oriented corners (zero for circular rings).
    pub slope_pitch: f32,
    pub slope_roll: f32,
}

impl TerrainCollider {
    /// Pre-bakes the `161 x 161` inner terrain mesh vertex heights identically to `build_terrain_mesh`.
    #[inline(never)]
    pub fn from_map(map: &MapSpec) -> Self {
        let mut heights = Vec::with_capacity(TERRAIN_GRID_STRIDE * TERRAIN_GRID_STRIDE);
        for iz in 0..=TERRAIN_INNER_CELLS {
            let z = -TERRAIN_INNER_HALF + (iz as f32) * TERRAIN_CELL_STEP;
            for ix in 0..=TERRAIN_INNER_CELLS {
                let x = -TERRAIN_INNER_HALF + (ix as f32) * TERRAIN_CELL_STEP;
                heights.push(map.terrain_height(x, z));
            }
        }
        Self { heights }
    }

    /// Test-only helper to sculpt deterministic synthetic pits, craters, ramps, or ravines.
    #[cfg(test)]
    pub fn set_height_fn(&mut self, mut f: impl FnMut(f32, f32) -> f32) {
        for iz in 0..=TERRAIN_INNER_CELLS {
            let z = -TERRAIN_INNER_HALF + (iz as f32) * TERRAIN_CELL_STEP;
            for ix in 0..=TERRAIN_INNER_CELLS {
                let x = -TERRAIN_INNER_HALF + (ix as f32) * TERRAIN_CELL_STEP;
                self.heights[iz * TERRAIN_GRID_STRIDE + ix] = f(x, z);
            }
        }
    }

    #[inline]
    fn grid_h(&self, ix: usize, iz: usize) -> f32 {
        self.heights
            .get(iz * TERRAIN_GRID_STRIDE + ix)
            .copied()
            .unwrap_or(0.0)
    }

    /// Exact barycentric triangle `(height, unit_normal)` matching the rendered `MeshId::Terrain`
    /// triangles (`[v00, v01, v10]` for `u + v <= 1`, `[v10, v01, v11]` for `u + v > 1`).
    /// Falls back to analytical `MapSpec` outside `[-1300..+1300]`.
    #[inline(never)]
    pub fn sample(&self, map: &MapSpec, x: f32, z: f32) -> (f32, Vec3) {
        let fx = (x + TERRAIN_INNER_HALF) / TERRAIN_CELL_STEP;
        let fz = (z + TERRAIN_INNER_HALF) / TERRAIN_CELL_STEP;
        if fx < 0.0
            || fz < 0.0
            || fx >= (TERRAIN_INNER_CELLS as f32)
            || fz >= (TERRAIN_INNER_CELLS as f32)
        {
            return (map.terrain_height(x, z), map.terrain_normal(x, z));
        }

        let ix = (fx as usize).min(TERRAIN_INNER_CELLS - 1);
        let iz = (fz as usize).min(TERRAIN_INNER_CELLS - 1);
        let u = fx - (ix as f32);
        let v = fz - (iz as f32);

        let h00 = self.grid_h(ix, iz);
        let h10 = self.grid_h(ix + 1, iz);
        let h01 = self.grid_h(ix, iz + 1);
        let h11 = self.grid_h(ix + 1, iz + 1);

        if u + v <= 1.0 {
            let h = h00 + (h10 - h00) * u + (h01 - h00) * v;
            let n = Vec3::new(h00 - h10, TERRAIN_CELL_STEP, h00 - h01).normalize_or_zero();
            (h, n)
        } else {
            let h = h11 + (h01 - h11) * (1.0 - u) + (h10 - h11) * (1.0 - v);
            let n = Vec3::new(h01 - h11, TERRAIN_CELL_STEP, h10 - h11).normalize_or_zero();
            (h, n)
        }
    }

    /// Exact rendered terrain height at `(x, z)` in O(1) inside the battlefield.
    #[inline]
    pub fn height(&self, map: &MapSpec, x: f32, z: f32) -> f32 {
        self.sample(map, x, z).0
    }

    /// Exact rendered terrain normal at `(x, z)`.
    #[inline]
    pub fn normal(&self, map: &MapSpec, x: f32, z: f32) -> Vec3 {
        self.sample(map, x, z).1
    }

    /// Multi-point circular footprint query (center + 4 cardinal ring samples at `radius`).
    #[inline(never)]
    pub fn sample_circle(&self, map: &MapSpec, x: f32, z: f32, radius: f32) -> FootprintSample {
        let (cy, cn) = self.sample(map, x, z);
        let mut max_y = cy;
        let mut sum_y = cy;
        let mut steep_n = cn;
        let mut steep_y = cy;
        let r = radius.max(0.1);
        for &(dx, dz) in &[(r, 0.0f32), (-r, 0.0), (0.0, r), (0.0, -r)] {
            let (hy, hn) = self.sample(map, x + dx, z + dz);
            max_y = max_y.max(hy);
            sum_y += hy;
            if hn.y < steep_n.y {
                steep_n = hn;
                steep_y = hy;
            }
        }
        FootprintSample {
            center_y: cy,
            max_y,
            avg_y: sum_y * 0.2,
            center_normal: cn,
            steepest_normal: steep_n,
            steepest_y: steep_y,
            slope_pitch: 0.0,
            slope_roll: 0.0,
        }
    }

    /// Multi-point oriented rectangular footprint for Hover Tanks (`half_w`, `half_l`, heading `yaw`).
    /// Samples center + 4 chassis corners to compute exact plane tilt so nose & skirts never clip hills.
    #[inline(never)]
    pub fn sample_oriented_hull(
        &self,
        map: &MapSpec,
        x: f32,
        z: f32,
        yaw: f32,
        half_w: f32,
        half_l: f32,
    ) -> FootprintSample {
        let (s, c) = yaw.sin_cos();
        let fwd_x = -s;
        let fwd_z = -c;
        let right_x = c;
        let right_z = -s;

        let (cy, cn) = self.sample(map, x, z);
        let (fl_y, fl_n) = self.sample(
            map,
            x + fwd_x * half_l - right_x * half_w,
            z + fwd_z * half_l - right_z * half_w,
        );
        let (fr_y, fr_n) = self.sample(
            map,
            x + fwd_x * half_l + right_x * half_w,
            z + fwd_z * half_l + right_z * half_w,
        );
        let (rl_y, rl_n) = self.sample(
            map,
            x - fwd_x * half_l - right_x * half_w,
            z - fwd_z * half_l - right_z * half_w,
        );
        let (rr_y, rr_n) = self.sample(
            map,
            x - fwd_x * half_l + right_x * half_w,
            z - fwd_z * half_l + right_z * half_w,
        );

        let mut max_y = cy;
        let mut steep_n = cn;
        let mut steep_y = cy;
        for &(hy, hn) in &[(fl_y, fl_n), (fr_y, fr_n), (rl_y, rl_n), (rr_y, rr_n)] {
            max_y = max_y.max(hy);
            if hn.y < steep_n.y {
                steep_n = hn;
                steep_y = hy;
            }
        }

        let front_y = 0.5 * (fl_y + fr_y);
        let rear_y = 0.5 * (rl_y + rr_y);
        let left_y = 0.5 * (fl_y + rl_y);
        let right_y = 0.5 * (fr_y + rr_y);

        // Positive pitch raises the nose (-Z); positive roll dips the right flank (+X).
        let slope_pitch = clamp(
            ((front_y - rear_y) / (2.0 * half_l).max(1.0)).atan(),
            -0.38,
            0.38,
        );
        let slope_roll = clamp(
            ((left_y - right_y) / (2.0 * half_w).max(1.0)).atan(),
            -0.34,
            0.34,
        );

        FootprintSample {
            center_y: cy,
            max_y,
            avg_y: 0.25 * (fl_y + fr_y + rl_y + rr_y),
            center_normal: cn,
            steepest_normal: steep_n,
            steepest_y: steep_y,
            slope_pitch,
            slope_roll,
        }
    }

    /// Adaptive swept raycast against the rendered terrain surface + vertical `clearance`.
    /// Returns `(hit_distance, terrain_normal)` for the earliest crossing along `[origin, origin + dir * max_t]`.
    #[inline(never)]
    pub fn raycast(
        &self,
        map: &MapSpec,
        origin: Vec3,
        dir: Vec3,
        max_t: f32,
        clearance: f32,
    ) -> Option<(f32, Vec3)> {
        if max_t <= 1e-4 {
            return None;
        }
        // Quick altitude early-out: battlefield mountain peaks never exceed ~460m.
        let end_y = origin.y + dir.y * max_t;
        if origin.y > 520.0 && end_y > 520.0 {
            return None;
        }

        let step = if max_t <= 36.0 {
            0.75f32
        } else if max_t <= 160.0 {
            2.0
        } else {
            4.5
        };
        let steps = ((max_t / step).ceil() as usize).clamp(4, 160);
        let dt = max_t / (steps as f32);

        let mut prev_t = 0.0f32;
        for i in 1..=steps {
            let t = (i as f32) * dt;
            let p = origin + dir * t;
            let (ty, tn) = self.sample(map, p.x, p.z);
            if p.y <= ty + clearance {
                // Binary refine crossing to ~0.02m precision.
                let mut lo = prev_t;
                let mut hi = t;
                let mut best_n = tn;
                for _ in 0..6 {
                    let mid = 0.5 * (lo + hi);
                    let mp = origin + dir * mid;
                    let (my, mn) = self.sample(map, mp.x, mp.z);
                    if mp.y <= my + clearance {
                        hi = mid;
                        best_n = mn;
                    } else {
                        lo = mid;
                    }
                }
                return Some((hi, best_n));
            }
            prev_t = t;
        }
        None
    }
}
