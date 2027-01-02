//! Single-level procedural indoor architecture, local-frame OBB colliders, swept raycasts,
//! interior lighting, and precomputed portal `NavGraph` routing (PRD 018).

use crate::math::{Aabb, PI, Quat, Rng, Vec2, Vec3, Vec3Swizzles, clamp};
use crate::terrain_math::{BiomeId, BuildingDensity, MAX_CPS, MapArchetype, MapSize, MapSpec};
use crate::types::{Faction, FloorplanRect, PointLight, RenderInstance};

use super::geom::{
    ArchPalette, BoxEmitter, S_DECK, S_DECOR, S_GLOW, S_SILL, S_TRIM, S_WALL, arch_palette,
    dist_point_to_segment_2d, footprint_height_range, point_near_tank_lanes, rot_xz,
};

pub const MAX_NAV_NODES: usize = 512;
const MAX_MIXED_LARGE_BUILDINGS: usize = 42;
pub const MAX_ARCH_VISUALS: usize = 1850;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ArchBoxKind {
    /// Full-height structural wall/pillar/lintel: blocks movement, vehicles, shots, LOS, camera.
    SolidWall = 0,
    /// Walkable ground floor pad (`max.y`) or overhead roof (`min.y` ceiling + blocks air fire).
    FloorDeck = 1,
    /// Waist-high embrasure sill (`0..1.18m`): blocks movement, permits eye-level shots & LOS.
    WindowSlit = 2,
    /// Infantry-only mag-con launch bay shield: blocks troopers on foot, permeable to Starfighters & fire.
    HangarShield = 3,
}

/// Lifecycle state for a timed motorized dual-leaf Blast Door (PRD 025).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BlastDoorState {
    Closed = 0,
    Opening = 1,
    Open = 2,
    Closing = 3,
}

pub const BLAST_DOOR_OPEN_SEC: f32 = 1.1;
pub const BLAST_DOOR_HOLD_SEC: f32 = 3.5;
pub const BLAST_DOOR_CLOSE_SEC: f32 = 1.1;
pub const BLAST_DOOR_CLEAR_FRAC: f32 = 0.72;
pub const BLAST_DOOR_TRIGGER_DIST: f32 = 8.0;
pub const BLAST_DOOR_HOLD_DIST: f32 = 5.8;

/// Animated dual-leaf sliding armored Blast Door with non-instant tactical timing.
#[derive(Debug, Clone, Copy)]
pub struct BlastDoor {
    pub center: Vec3,
    /// `true` = doorway wall runs along X (leaves slide left/right along X); `false` = along Z.
    pub axis_x: bool,
    pub opening_width: f32,
    pub door_height: f32,
    pub thickness: f32,
    pub open_frac: f32,
    pub hold_timer: f32,
    pub state: BlastDoorState,
}

impl BlastDoor {
    pub const fn new(
        center: Vec3,
        axis_x: bool,
        opening_width: f32,
        door_height: f32,
        thickness: f32,
    ) -> Self {
        Self {
            center,
            axis_x,
            opening_width,
            door_height,
            thickness,
            open_frac: 0.0,
            hold_timer: 0.0,
            state: BlastDoorState::Closed,
        }
    }

    #[inline]
    pub fn is_passable(&self) -> bool {
        self.open_frac >= BLAST_DOOR_CLEAR_FRAC
    }

    /// Triggers this door to begin opening (returns `true` if a new cycle just started).
    #[inline]
    pub fn trigger_open(&mut self) -> bool {
        match self.state {
            BlastDoorState::Closed | BlastDoorState::Closing => {
                self.state = BlastDoorState::Opening;
                self.hold_timer = BLAST_DOOR_HOLD_SEC;
                true
            }
            BlastDoorState::Open => {
                self.hold_timer = BLAST_DOOR_HOLD_SEC;
                false
            }
            BlastDoorState::Opening => false,
        }
    }

    /// Returns up to 2 live world-space solid AABB colliders for the sliding armored leaves.
    /// While `open_frac < BLAST_DOOR_CLEAR_FRAC`, seals the full doorway against troopers & shots;
    /// once `>= 0.72`, retracts smoothly into the left & right jambs.
    #[inline(never)]
    pub fn solid_aabbs(&self) -> ([Aabb; 2], usize) {
        let dummy = Aabb::new(Vec3::ZERO, Vec3::ZERO);
        if self.open_frac >= 0.98 {
            return ([dummy, dummy], 0);
        }
        let hw = self.opening_width * 0.5;
        let ht = self.thickness * 0.5;
        let y0 = self.center.y;
        let y1 = self.center.y + self.door_height;
        let make = |s0: f32, s1: f32| -> Aabb {
            if self.axis_x {
                Aabb::new(
                    Vec3::new(self.center.x + s0, y0, self.center.z - ht),
                    Vec3::new(self.center.x + s1, y1, self.center.z + ht),
                )
            } else {
                Aabb::new(
                    Vec3::new(self.center.x - ht, y0, self.center.z + s0),
                    Vec3::new(self.center.x + ht, y1, self.center.z + s1),
                )
            }
        };
        if self.open_frac < BLAST_DOOR_CLEAR_FRAC {
            ([make(-hw, hw), dummy], 1)
        } else {
            let clear_half = hw * self.open_frac;
            if hw - clear_half <= 0.08 {
                ([dummy, dummy], 0)
            } else {
                ([make(-hw, -clear_half), make(clear_half, hw)], 2)
            }
        }
    }

    /// Steps one fixed tick against nearby alive trooper positions.
    /// Returns `Some(opening)` if a new opening or closing pneumatic cycle just began.
    #[inline(never)]
    pub fn step(&mut self, dt: f32, trooper_positions: &[Vec3]) -> Option<bool> {
        let mut near_trigger = false;
        let mut near_hold = false;
        let trig_r2 = BLAST_DOOR_TRIGGER_DIST * BLAST_DOOR_TRIGGER_DIST;
        let hold_r2 = BLAST_DOOR_HOLD_DIST * BLAST_DOOR_HOLD_DIST;
        for &tp in trooper_positions {
            if (tp.y - self.center.y).abs() > 8.0 {
                continue;
            }
            let dx = tp.x - self.center.x;
            let dz = tp.z - self.center.z;
            let d2 = dx * dx + dz * dz;
            if d2 <= hold_r2 {
                near_hold = true;
                near_trigger = true;
                break;
            } else if d2 <= trig_r2 {
                near_trigger = true;
            }
        }

        let mut started: Option<bool> = None;
        match self.state {
            BlastDoorState::Closed => {
                self.open_frac = 0.0;
                if near_trigger {
                    self.state = BlastDoorState::Opening;
                    self.hold_timer = BLAST_DOOR_HOLD_SEC;
                    started = Some(true);
                }
            }
            BlastDoorState::Opening => {
                self.open_frac = (self.open_frac + dt / BLAST_DOOR_OPEN_SEC).min(1.0);
                if self.open_frac >= 1.0 {
                    self.state = BlastDoorState::Open;
                    self.hold_timer = BLAST_DOOR_HOLD_SEC;
                }
            }
            BlastDoorState::Open => {
                self.open_frac = 1.0;
                if near_trigger {
                    self.hold_timer = BLAST_DOOR_HOLD_SEC;
                } else {
                    self.hold_timer -= dt;
                    if self.hold_timer <= 0.0 {
                        self.state = BlastDoorState::Closing;
                        started = Some(false);
                    }
                }
            }
            BlastDoorState::Closing => {
                if near_hold || near_trigger {
                    // Anti-crush / anti-trap: reverse cleanly to Opening immediately!
                    self.state = BlastDoorState::Opening;
                    self.hold_timer = BLAST_DOOR_HOLD_SEC;
                    started = Some(true);
                } else {
                    self.open_frac = (self.open_frac - dt / BLAST_DOOR_CLOSE_SEC).max(0.0);
                    if self.open_frac <= 0.0 {
                        self.state = BlastDoorState::Closed;
                    }
                }
            }
        }
        started
    }
}

/// Metadata for a launchable Indoor Base Starfighter Hangar Bay (CP A / CP E).
#[derive(Debug, Clone, Copy)]
pub struct HangarBaySpec {
    pub faction: Faction,
    pub min: Vec3,
    pub max: Vec3,
    pub mouth_center: Vec3,
    pub mouth_half_w: f32,
    pub mouth_half_h: f32,
    pub launch_dir: Vec3,
    pub ship_spawn: Vec3,
}

impl HangarBaySpec {
    #[inline]
    pub fn contains(&self, p: Vec3) -> bool {
        p.x >= self.min.x
            && p.x <= self.max.x
            && p.y >= self.min.y - 1.0
            && p.y <= self.max.y + 1.0
            && p.z >= self.min.z
            && p.z <= self.max.z
    }
}

/// Local-space axis-aligned box inside a rotated `BuildingInstance`.
#[derive(Debug, Clone, Copy)]
pub struct ArchBox {
    pub min: Vec3,
    pub max: Vec3,
    pub kind: ArchBoxKind,
}

/// A single rotated compound building / covered passageway / urban alley block.
#[derive(Debug, Clone)]
pub struct BuildingInstance {
    pub origin: Vec3,
    pub yaw: f32,
    pub rot: Quat,
    pub inv_rot: Quat,
    pub world_aabb: Aabb,
    pub box_start: u16,
    pub box_len: u16,
    pub is_roofed: bool,
    pub is_compound: bool,
}

/// Lightweight portal/waypoint node for indoor-capable AI routing.
#[derive(Debug, Clone, Copy)]
pub struct NavNode {
    pub pos: Vec3,
    pub cp_id: Option<u8>,
    pub indoor: bool,
}

/// Precomputed `O(1)` next-hop routing graph covering CPs, doorways, hallways, and alleys.
#[derive(Debug, Clone, Default)]
pub struct NavGraph {
    pub nodes: Vec<NavNode>,
    pub edges: Vec<(u16, u16, f32)>,
    /// `next_hop[node_idx][cp_idx]` = next node index toward Command Post `cp_idx` (`u16::MAX` = none).
    pub next_hop: Vec<[u16; MAX_CPS]>,
    /// `dist_to_cp[node_idx][cp_idx]` = precomputed shortest-path cost to Command Post `cp_idx`.
    pub dist_to_cp: Vec<[f32; MAX_CPS]>,
}

impl NavGraph {
    fn push_node(&mut self, pos: Vec3, cp_id: Option<u8>, indoor: bool) -> Option<u16> {
        if self.nodes.len() >= MAX_NAV_NODES {
            return None;
        }
        let id = self.nodes.len() as u16;
        self.nodes.push(NavNode { pos, cp_id, indoor });
        Some(id)
    }

    pub(crate) fn push_node_pub(
        &mut self,
        pos: Vec3,
        cp_id: Option<u8>,
        indoor: bool,
    ) -> Option<u16> {
        self.push_node(pos, cp_id, indoor)
    }

    fn push_edge(&mut self, a: u16, b: u16, weight_scale: f32) {
        if a == b {
            return;
        }
        let (Some(na), Some(nb)) = (self.nodes.get(a as usize), self.nodes.get(b as usize)) else {
            return;
        };
        let d = na.pos.distance(nb.pos).max(1.0);
        self.edges.push((a, b, d * weight_scale));
    }

    pub(crate) fn push_edge_pub(&mut self, a: u16, b: u16, weight_scale: f32) {
        self.push_edge(a, b, weight_scale);
    }

    /// Runs up to `MAX_CPS` reverse Dijkstra sweeps (one per Command Post) in `< 0.25 ms`.
    #[inline(never)]
    pub fn build_routing_tables(&mut self) {
        let n = self.nodes.len().min(MAX_NAV_NODES);
        self.next_hop = vec![[u16::MAX; MAX_CPS]; n];
        self.dist_to_cp = vec![[f32::INFINITY; MAX_CPS]; n];
        if n == 0 {
            return;
        }

        let mut dist = [f32::INFINITY; MAX_NAV_NODES];
        let mut visited = [false; MAX_NAV_NODES];
        let mut parent = [u16::MAX; MAX_NAV_NODES];

        for cp in 0..MAX_CPS {
            let Some(goal) = self.nodes.iter().position(|nd| nd.cp_id == Some(cp as u8)) else {
                continue;
            };
            dist.fill(f32::INFINITY);
            visited.fill(false);
            parent.fill(u16::MAX);
            if let Some(slot) = dist.get_mut(goal) {
                *slot = 0.0;
            }
            if let Some(slot) = parent.get_mut(goal) {
                *slot = goal as u16;
            }

            for _ in 0..n {
                let mut u = usize::MAX;
                let mut best = f32::INFINITY;
                for (i, (&vis, &d)) in visited.iter().zip(dist.iter()).take(n).enumerate() {
                    if !vis && d < best {
                        best = d;
                        u = i;
                    }
                }
                if u == usize::MAX {
                    break;
                }
                if let Some(slot) = visited.get_mut(u) {
                    *slot = true;
                }
                let dist_u = dist.get(u).copied().unwrap_or(f32::INFINITY);

                for &(ea, eb, w) in &self.edges {
                    let dst = if ea as usize == u {
                        eb as usize
                    } else if eb as usize == u {
                        ea as usize
                    } else {
                        continue;
                    };
                    if visited.get(dst) == Some(&false) {
                        let cand = dist_u + w;
                        if let Some(d_slot) = dist.get_mut(dst)
                            && cand < *d_slot
                        {
                            *d_slot = cand;
                            if let Some(p_slot) = parent.get_mut(dst) {
                                *p_slot = u as u16;
                            }
                        }
                    }
                }
            }

            for ((row, drow), (&p, &dv)) in self
                .next_hop
                .iter_mut()
                .zip(self.dist_to_cp.iter_mut())
                .zip(parent.iter().zip(dist.iter()))
            {
                row[cp] = p;
                drow[cp] = dv;
            }
        }
    }

    /// Returns the next world waypoint toward `target_cp` from `pos`, or `None` when already
    /// close enough for direct CP movement.
    #[inline(never)]
    pub fn next_waypoint(&self, pos: Vec3, target_cp: usize) -> Option<Vec3> {
        if target_cp >= MAX_CPS || self.nodes.is_empty() {
            return None;
        }
        let mut best_idx = usize::MAX;
        let mut best_d2 = 72.0f32 * 72.0;
        for (i, nd) in self.nodes.iter().enumerate() {
            let dx = nd.pos.x - pos.x;
            let dz = nd.pos.z - pos.z;
            let d2 = dx * dx + dz * dz;
            if d2 < best_d2 {
                best_d2 = d2;
                best_idx = i;
            }
        }
        if best_idx == usize::MAX {
            return None;
        }
        let hop = *self.next_hop.get(best_idx)?.get(target_cp)?;
        if hop == u16::MAX || hop as usize == best_idx {
            return None;
        }
        let cur_nd = *self.nodes.get(best_idx)?;
        let hop_nd = *self.nodes.get(hop as usize)?;
        // If we are still > 5m from our entry threshold node, steer into it first unless hop is closer
        let d_cur = (cur_nd.pos.xz() - pos.xz()).length();
        let d_hop = (hop_nd.pos.xz() - pos.xz()).length();
        if d_cur > 5.0 && d_cur + 4.0 < d_hop {
            Some(cur_nd.pos)
        } else {
            Some(hop_nd.pos)
        }
    }
}

/// Complete generated architectural layer owned by `World`.
#[derive(Debug, Clone, Default)]
pub struct ArchitectureWorld {
    pub buildings: Vec<BuildingInstance>,
    pub boxes: Vec<ArchBox>,
    pub visuals: Vec<RenderInstance>,
    pub lights: Vec<PointLight>,
    pub nav: NavGraph,
    pub is_indoor_base: bool,
    pub blast_doors: Vec<BlastDoor>,
    pub floorplan_rects: Vec<FloorplanRect>,
    pub hangar_bays: [Option<HangarBaySpec>; 2],
    pub outposts: Vec<super::outpost::OutpostMeta>,
    pub outpost_ramps: Vec<super::outpost::OutpostRampSpec>,
}

/// Exact slab ray-AABB test returning `(hit_t, outward_normal)` for `t in [0.0, max_t]`.
#[inline(never)]
pub fn ray_aabb_with_normal(
    min: Vec3,
    max: Vec3,
    origin: Vec3,
    dir: Vec3,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    let mut tmin = 0.0f32;
    let mut tmax = max_t;
    let mut hit_axis = -1i32;
    let mut hit_sign = 1.0f32;

    let axes = [
        (origin.x, dir.x, min.x, max.x),
        (origin.y, dir.y, min.y, max.y),
        (origin.z, dir.z, min.z, max.z),
    ];
    for (i, &(oi, di, bmini, bmaxi)) in axes.iter().enumerate() {
        if di.abs() < 1e-8 {
            if oi < bmini || oi > bmaxi {
                return None;
            }
        } else {
            let inv = 1.0 / di;
            let mut t1 = (bmini - oi) * inv;
            let mut t2 = (bmaxi - oi) * inv;
            let mut sign = -1.0f32;
            if t1 > t2 {
                core::mem::swap(&mut t1, &mut t2);
                sign = 1.0;
            }
            if t1 > tmin {
                tmin = t1;
                hit_axis = i as i32;
                hit_sign = sign;
            }
            tmax = tmax.min(t2);
            if tmin > tmax {
                return None;
            }
        }
    }

    let normal = match hit_axis {
        0 => Vec3::new(hit_sign, 0.0, 0.0),
        1 => Vec3::new(0.0, hit_sign, 0.0),
        2 => Vec3::new(0.0, 0.0, hit_sign),
        _ => {
            // Origin started inside the box: push along nearest outward face
            let dx0 = (origin.x - min.x).abs();
            let dx1 = (max.x - origin.x).abs();
            let dy0 = (origin.y - min.y).abs();
            let dy1 = (max.y - origin.y).abs();
            let dz0 = (origin.z - min.z).abs();
            let dz1 = (max.z - origin.z).abs();
            let m = dx0.min(dx1).min(dy0).min(dy1).min(dz0).min(dz1);
            if (m - dx0).abs() < 1e-4 {
                Vec3::new(-1.0, 0.0, 0.0)
            } else if (m - dx1).abs() < 1e-4 {
                Vec3::new(1.0, 0.0, 0.0)
            } else if (m - dy0).abs() < 1e-4 {
                Vec3::new(0.0, -1.0, 0.0)
            } else if (m - dy1).abs() < 1e-4 {
                Vec3::new(0.0, 1.0, 0.0)
            } else if (m - dz0).abs() < 1e-4 {
                Vec3::new(0.0, 0.0, -1.0)
            } else {
                Vec3::new(0.0, 0.0, 1.0)
            }
        }
    };
    Some((tmin, normal))
}

impl ArchitectureWorld {
    /// Resolves horizontal circle-vs-local-OBB collision for infantry (`r ~ 0.65`) or hover tanks (`r ~ 3.8`).
    #[inline(never)]
    pub fn resolve_collision(&self, pos: Vec3, radius: f32, height: f32) -> Vec3 {
        let mut out = pos;
        let is_vehicle = radius >= 2.2;
        for b in &self.buildings {
            if out.x + radius < b.world_aabb.min.x
                || out.x - radius > b.world_aabb.max.x
                || out.z + radius < b.world_aabb.min.z
                || out.z - radius > b.world_aabb.max.z
                || out.y > b.world_aabb.max.y
                || out.y + height < b.world_aabb.min.y
            {
                continue;
            }
            let mut local = b.inv_rot.mul_vec3(out - b.origin);
            let mut moved = false;
            let start = b.box_start as usize;
            let end = start + b.box_len as usize;
            let Some(boxes) = self.boxes.get(start..end) else {
                continue;
            };
            for bx in boxes {
                match bx.kind {
                    ArchBoxKind::FloorDeck => {
                        // Ground floor pad is walked on; overhead roof only blocks vehicles with low clearance
                        if !is_vehicle || bx.min.y <= 0.5 || bx.min.y >= 5.6 {
                            continue;
                        }
                    }
                    ArchBoxKind::SolidWall | ArchBoxKind::WindowSlit => {
                        if local.y + 0.18 >= bx.max.y || local.y + height <= bx.min.y {
                            continue;
                        }
                    }
                    ArchBoxKind::HangarShield => {
                        if is_vehicle || local.y + 0.18 >= bx.max.y || local.y + height <= bx.min.y
                        {
                            continue;
                        }
                    }
                }
                let cx = clamp(local.x, bx.min.x, bx.max.x);
                let cz = clamp(local.z, bx.min.z, bx.max.z);
                let dx = local.x - cx;
                let dz = local.z - cz;
                let d2 = dx * dx + dz * dz;
                if d2 < radius * radius {
                    moved = true;
                    if d2 > 1e-6 {
                        let d = d2.sqrt();
                        let push = radius - d;
                        local.x += (dx / d) * push;
                        local.z += (dz / d) * push;
                    } else {
                        let l = (local.x - bx.min.x).abs();
                        let r = (bx.max.x - local.x).abs();
                        let bk = (local.z - bx.min.z).abs();
                        let fr = (bx.max.z - local.z).abs();
                        let m = l.min(r).min(bk).min(fr);
                        if (m - l).abs() < 1e-4 {
                            local.x = bx.min.x - radius;
                        } else if (m - r).abs() < 1e-4 {
                            local.x = bx.max.x + radius;
                        } else if (m - bk).abs() < 1e-4 {
                            local.z = bx.min.z - radius;
                        } else {
                            local.z = bx.max.z + radius;
                        }
                    }
                }
            }
            if moved {
                let world_p = b.origin + b.rot.mul_vec3(local);
                out.x = world_p.x;
                out.z = world_p.z;
            }
        }
        // Resolve against live closed/cycling Blast Doors
        for door in &self.blast_doors {
            let (aabbs, n) = door.solid_aabbs();
            for ab in aabbs.iter().take(n) {
                if out.y + 0.18 >= ab.max.y || out.y + height <= ab.min.y {
                    continue;
                }
                let cx = clamp(out.x, ab.min.x, ab.max.x);
                let cz = clamp(out.z, ab.min.z, ab.max.z);
                let dx = out.x - cx;
                let dz = out.z - cz;
                let d2 = dx * dx + dz * dz;
                if d2 < radius * radius {
                    if d2 > 1e-6 {
                        let d = d2.sqrt();
                        let push = radius - d;
                        out.x += (dx / d) * push;
                        out.z += (dz / d) * push;
                    } else if door.axis_x {
                        out.z = if out.z < door.center.z {
                            ab.min.z - radius
                        } else {
                            ab.max.z + radius
                        };
                    } else {
                        out.x = if out.x < door.center.x {
                            ab.min.x - radius
                        } else {
                            ab.max.x + radius
                        };
                    }
                }
            }
        }
        out
    }

    /// Returns the highest walkable single-level ground floor deck at `(x, z)`.
    #[inline(never)]
    pub fn ground_floor_y(&self, x: f32, z: f32) -> Option<f32> {
        let mut best: Option<f32> = None;
        for b in &self.buildings {
            if x < b.world_aabb.min.x - 0.5
                || x > b.world_aabb.max.x + 0.5
                || z < b.world_aabb.min.z - 0.5
                || z > b.world_aabb.max.z + 0.5
            {
                continue;
            }
            let local = b
                .inv_rot
                .mul_vec3(Vec3::new(x - b.origin.x, 0.0, z - b.origin.z));
            let start = b.box_start as usize;
            let end = start + b.box_len as usize;
            let Some(boxes) = self.boxes.get(start..end) else {
                continue;
            };
            for bx in boxes {
                if bx.kind != ArchBoxKind::FloorDeck || bx.max.y > 0.8 {
                    continue;
                }
                if local.x >= bx.min.x
                    && local.x <= bx.max.x
                    && local.z >= bx.min.z
                    && local.z <= bx.max.z
                {
                    let top_y = b.origin.y + bx.max.y;
                    best = Some(best.map_or(top_y, |cur| cur.max(top_y)));
                }
            }
        }
        best
    }

    /// Returns `true` if a cylinder at `(pos, radius, height)` intersects any solid wall/sill OBB.
    #[inline(never)]
    pub fn overlaps_solid(&self, pos: Vec3, radius: f32, height: f32) -> bool {
        let resolved = self.resolve_collision(pos, radius, height);
        (resolved.x - pos.x).powi(2) + (resolved.z - pos.z).powi(2) > 1e-4
    }

    /// Returns the highest walkable interior ground floor deck beneath `pos.y + 0.72` (single-level).
    #[inline(never)]
    pub fn floor_support_y(&self, pos: Vec3) -> Option<f32> {
        let mut best: Option<f32> = None;
        for b in &self.buildings {
            if pos.x < b.world_aabb.min.x - 0.5
                || pos.x > b.world_aabb.max.x + 0.5
                || pos.z < b.world_aabb.min.z - 0.5
                || pos.z > b.world_aabb.max.z + 0.5
            {
                continue;
            }
            let local = b.inv_rot.mul_vec3(pos - b.origin);
            let start = b.box_start as usize;
            let end = start + b.box_len as usize;
            let Some(boxes) = self.boxes.get(start..end) else {
                continue;
            };
            for bx in boxes {
                if bx.kind != ArchBoxKind::FloorDeck {
                    continue;
                }
                // Ground floor slabs have local max.y <= 0.6; overhead roofs stay above player
                if bx.max.y > 0.8 {
                    continue;
                }
                if local.x >= bx.min.x
                    && local.x <= bx.max.x
                    && local.z >= bx.min.z
                    && local.z <= bx.max.z
                {
                    let top_y = b.origin.y + bx.max.y;
                    if top_y <= pos.y + 0.75 {
                        best = Some(best.map_or(top_y, |cur| cur.max(top_y)));
                    }
                }
            }
        }
        best
    }

    /// Returns the lowest overhead roof underside (`min.y`) directly above `pos`, clamping jumps/jetpacks.
    #[inline(never)]
    pub fn ceiling_limit_y(&self, pos: Vec3, radius: f32) -> Option<f32> {
        let mut lowest: Option<f32> = None;
        let pad = radius * 0.65;
        for b in &self.buildings {
            if !b.is_roofed
                || pos.x + pad < b.world_aabb.min.x
                || pos.x - pad > b.world_aabb.max.x
                || pos.z + pad < b.world_aabb.min.z
                || pos.z - pad > b.world_aabb.max.z
            {
                continue;
            }
            let local = b.inv_rot.mul_vec3(pos - b.origin);
            let start = b.box_start as usize;
            let end = start + b.box_len as usize;
            let Some(boxes) = self.boxes.get(start..end) else {
                continue;
            };
            for bx in boxes {
                if bx.kind != ArchBoxKind::FloorDeck || bx.min.y < 2.0 {
                    continue;
                }
                if local.x + pad >= bx.min.x
                    && local.x - pad <= bx.max.x
                    && local.z + pad >= bx.min.z
                    && local.z - pad <= bx.max.z
                {
                    let ceil_y = b.origin.y + bx.min.y;
                    if ceil_y > pos.y + 0.5 {
                        lowest = Some(lowest.map_or(ceil_y, |cur| cur.min(ceil_y)));
                    }
                }
            }
        }
        lowest
    }

    /// Swept raycast against all solid walls & roofs (and optionally waist-high `WindowSlit`s).
    /// Returns nearest `(hit_dist, world_normal)`.
    #[inline]
    pub fn raycast(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_t: f32,
        include_window_sills: bool,
    ) -> Option<(f32, Vec3)> {
        self.raycast_inner(origin, dir, max_t, 0.0, include_window_sills, true)
    }

    /// Swept raycast against all solid walls & sills padded horizontally by `pad_xz`
    /// so doorway-clearance queries honor infantry shoulder width.
    #[inline]
    pub fn raycast_padded(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_t: f32,
        pad_xz: f32,
        include_window_sills: bool,
    ) -> Option<(f32, Vec3)> {
        self.raycast_inner(origin, dir, max_t, pad_xz, include_window_sills, false)
    }

    #[inline(never)]
    fn raycast_inner(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_t: f32,
        pad_xz: f32,
        include_window_sills: bool,
        include_floors_and_doors: bool,
    ) -> Option<(f32, Vec3)> {
        let mut best_t = max_t;
        let mut best_n = Vec3::Y;
        let mut hit = false;
        let pad_v = Vec3::new(pad_xz, 0.0, pad_xz);

        for b in &self.buildings {
            let broad_hit = if pad_xz == 0.0 {
                b.world_aabb.ray_intersect(origin, dir, best_t).is_some()
            } else {
                ray_aabb_with_normal(
                    b.world_aabb.min - pad_v,
                    b.world_aabb.max + pad_v,
                    origin,
                    dir,
                    best_t,
                )
                .is_some()
            };
            if !broad_hit {
                continue;
            }
            let lo = b.inv_rot.mul_vec3(origin - b.origin);
            let ld = b.inv_rot.mul_vec3(dir);
            let start = b.box_start as usize;
            let Some(boxes) = self.boxes.get(start..start + b.box_len as usize) else {
                continue;
            };
            for bx in boxes {
                if bx.kind == ArchBoxKind::HangarShield
                    || (!include_floors_and_doors && bx.kind == ArchBoxKind::FloorDeck)
                    || (!include_window_sills && bx.kind == ArchBoxKind::WindowSlit)
                {
                    continue;
                }
                if let Some((t, ln)) =
                    ray_aabb_with_normal(bx.min - pad_v, bx.max + pad_v, lo, ld, best_t)
                {
                    let wn = b.rot.mul_vec3(ln).normalize_or_zero();
                    if !include_floors_and_doors && t <= 1e-4 && dir.dot(wn) >= -0.15 {
                        continue;
                    }
                    if t < best_t {
                        best_t = t;
                        best_n = wn;
                        hit = true;
                    }
                }
            }
        }
        if include_floors_and_doors {
            for door in &self.blast_doors {
                let (aabbs, n) = door.solid_aabbs();
                for ab in aabbs.iter().take(n) {
                    if let Some((t, wn)) = ray_aabb_with_normal(ab.min, ab.max, origin, dir, best_t)
                        && t < best_t
                    {
                        best_t = t;
                        best_n = wn;
                        hit = true;
                    }
                }
            }
        }
        hit.then_some((best_t, best_n))
    }

    /// Returns `true` if `pos` overlaps any building footprint padded horizontally by `margin`.
    pub fn overlaps_footprint(&self, x: f32, z: f32, margin: f32) -> bool {
        self.buildings.iter().any(|b| {
            x >= b.world_aabb.min.x - margin
                && x <= b.world_aabb.max.x + margin
                && z >= b.world_aabb.min.z - margin
                && z <= b.world_aabb.max.z + margin
        })
    }

    /// Returns `true` if a candidate rotated footprint `(x, z, yaw, hx, hz)` padded by `alley_gap`
    /// overlaps any existing building's world-space AABB.
    pub fn overlaps_rect(
        &self,
        x: f32,
        z: f32,
        yaw: f32,
        hx: f32,
        hz: f32,
        alley_gap: f32,
    ) -> bool {
        let (s, c) = yaw.sin_cos();
        let (ca, sa) = (c.abs(), s.abs());
        let whx = ca * hx + sa * hz + alley_gap;
        let whz = sa * hx + ca * hz + alley_gap;
        let min_x = x - whx;
        let max_x = x + whx;
        let min_z = z - whz;
        let max_z = z + whz;
        self.buildings.iter().any(|b| {
            max_x >= b.world_aabb.min.x
                && min_x <= b.world_aabb.max.x
                && max_z >= b.world_aabb.min.z
                && min_z <= b.world_aabb.max.z
        })
    }

    /// Generates the complete procedural architecture layer honoring `map.building_density`.
    pub fn generate(map: &MapSpec, rng: &mut Rng) -> Self {
        build_architecture(map, rng)
    }

    /// Returns the next world waypoint toward `target_cp` from `pos`, selecting only nodes
    /// reachable with shoulder-width doorway clearance without crossing solid walls or window sills.
    #[inline(never)]
    pub fn next_waypoint(&self, pos: Vec3, target_cp: usize) -> Option<Vec3> {
        if target_cp >= MAX_CPS || self.nav.nodes.is_empty() {
            return None;
        }
        let origin = pos + Vec3::new(0.0, 0.68, 0.0);
        let clear_to = |nd_pos: Vec3| -> bool {
            let target = Vec3::new(nd_pos.x, origin.y, nd_pos.z);
            let delta = target - origin;
            let dist = delta.length();
            dist <= 1.0
                || self
                    .raycast_padded(origin, delta / dist, (dist - 0.15).max(0.0), 0.62, true)
                    .is_none()
        };

        // Choose visible node within 180m (> max edge length 165m, eliminating mid-edge dead zones!)
        // minimizing `dist(pos, node) + graph_dist[node][target_cp]`.
        // Outdoor agents only anchor on outdoor road/doorway-threshold nodes (never jumping
        // straight to an interior node across a wall or doorway). Agents standing inside any
        // compound room/skylight/ruin (`is_in_floorplan`) may anchor on visible interior nodes.
        let indoors = self.is_indoor_base || self.is_indoors(pos) || self.is_in_floorplan(pos);
        let mut best_idx = usize::MAX;
        let mut best_cost = f32::INFINITY;
        for (i, nd) in self.nav.nodes.iter().enumerate() {
            if !indoors && nd.indoor {
                continue;
            }
            let gdist = self
                .nav
                .dist_to_cp
                .get(i)
                .map_or(f32::INFINITY, |r| r[target_cp]);
            if !gdist.is_finite() {
                continue;
            }
            let dx = nd.pos.x - pos.x;
            let dz = nd.pos.z - pos.z;
            let d2 = dx * dx + dz * dz;
            let max_r2 = if nd.indoor {
                36.0 * 36.0
            } else {
                180.0 * 180.0
            };
            if d2 >= max_r2 {
                continue;
            }
            let cost = d2.sqrt() + gdist;
            if cost < best_cost && clear_to(nd.pos) {
                best_cost = cost;
                best_idx = i;
            }
        }
        if best_idx == usize::MAX {
            return None;
        }
        let cur_nd = *self.nav.nodes.get(best_idx)?;
        let hop = *self.nav.next_hop.get(best_idx)?.get(target_cp)?;
        if hop == u16::MAX || hop as usize == best_idx {
            return None;
        }
        let hop_nd = *self.nav.nodes.get(hop as usize)?;
        // Monotonic shortest-path theorem: since `cur_nd` minimizes `dist(pos, nd) + gdist[nd][cp]`
        // among all visible nodes, walking straight to `cur_nd` strictly decreases cost while
        // preserving visibility (zero Voronoi/visibility ping-pong!). Once within 2.5m of `cur_nd`,
        // advance cleanly to `hop_nd`.
        let d_cur = (cur_nd.pos.xz() - pos.xz()).length();
        let d_hop = (hop_nd.pos.xz() - pos.xz()).length();
        let edge_len = (hop_nd.pos.xz() - cur_nd.pos.xz()).length().max(0.5);
        if clear_to(hop_nd.pos) || d_hop < edge_len * 0.92 {
            Some(hop_nd.pos)
        } else if d_cur > if self.is_indoor_base { 1.4 } else { 2.5 } {
            Some(cur_nd.pos)
        } else {
            Some(hop_nd.pos)
        }
    }

    /// Returns `true` if `pos` is sheltered beneath an architectural roof deck.
    pub fn is_indoors(&self, pos: Vec3) -> bool {
        self.ceiling_limit_y(pos, 0.3).is_some()
    }

    /// Returns `true` if `(pos.x, pos.z)` lies inside any emitted compound/base `FloorplanRect`.
    pub fn is_in_floorplan(&self, pos: Vec3) -> bool {
        self.floorplan_rects.iter().any(|r| {
            pos.x >= r.min_x - 0.5
                && pos.x <= r.max_x + 0.5
                && pos.z >= r.min_z - 0.5
                && pos.z <= r.max_z + 0.5
        })
    }

    /// Returns `Some(bay_idx)` if `pos` lies inside one of the Indoor Base Launch Hangar Bays.
    pub fn indoor_hangar_containing(&self, pos: Vec3) -> Option<usize> {
        for (i, bay) in self.hangar_bays.iter().enumerate() {
            if bay.is_some_and(|b| b.contains(pos)) {
                return Some(i);
            }
        }
        None
    }

    /// Returns `true` if a closed or partially-open `BlastDoor` sits directly ahead of `pos`
    /// along `dir` within `max_dist` (used by AI to hold/peek cleanly while the door cycles open).
    #[inline(never)]
    pub fn blocking_blast_door_ahead(&self, pos: Vec3, dir: Vec3, max_dist: f32) -> bool {
        if self.blast_doors.is_empty() {
            return false;
        }
        let d_xz = Vec2::new(dir.x, dir.z).normalize_or_zero();
        if d_xz.length_squared() < 0.25 {
            return false;
        }
        for door in &self.blast_doors {
            if door.is_passable() {
                continue;
            }
            let to = Vec2::new(door.center.x - pos.x, door.center.z - pos.z);
            let dist = to.length();
            if dist <= max_dist && dist > 0.25 {
                let align = (to / dist).dot(d_xz);
                if align >= 0.45 {
                    return true;
                }
            }
        }
        false
    }

    /// Returns the index of the nearest closed/closing `BlastDoor` within `max_dist` of `pos`.
    pub fn nearest_triggerable_door(&self, pos: Vec3, max_dist: f32) -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for (i, d) in self.blast_doors.iter().enumerate() {
            if d.state == BlastDoorState::Open {
                continue;
            }
            let dist = (Vec2::new(d.center.x - pos.x, d.center.z - pos.z)).length();
            if dist <= max_dist && best.is_none_or(|(_, bd)| dist < bd) {
                best = Some((i, dist));
            }
        }
        best.map(|(i, _)| i)
    }

    /// Steps all timed motorized `BlastDoor`s against alive trooper positions with zero heap alloc.
    /// Writes `(door_pos, opening)` audio cue events into `out_events` and returns the event count.
    #[inline(never)]
    pub fn step_blast_doors(
        &mut self,
        dt: f32,
        trooper_positions: &[Vec3],
        out_events: &mut [(Vec3, bool); 8],
    ) -> usize {
        let mut count = 0usize;
        for door in &mut self.blast_doors {
            if let Some(opening) = door.step(dt, trooper_positions)
                && count < out_events.len()
            {
                out_events[count] = (door.center + Vec3::new(0.0, 2.5, 0.0), opening);
                count += 1;
            }
        }
        count
    }
}

const ARCH_MATS: [[f32; 4]; 7] = [
    [0.28, 0.58, 0.0, 2.0],
    [0.52, 0.42, 0.0, 2.0],
    [0.34, 0.54, 0.0, 2.0],
    [0.52, 0.34, 0.0, 14.0],
    [0.32, 0.56, 0.0, 2.0],
    [0.0, 0.9, 2.5, 3.0],
    [0.0; 4],
];

// Color indices into `[&pal.wall, &pal.trim, &pal.floor, &pal.glow]`
const C_WALL: u8 = 0;
const C_TRIM: u8 = 1;
const C_FLOOR: u8 = 2;
const C_GLOW: u8 = 3;

#[inline]
fn biome_palette(biome: BiomeId, faction: Faction) -> ArchPalette {
    arch_palette(biome, faction, false, false)
}

struct BuildingTemplate {
    parts: &'static [(u8, u8, [i16; 6])],
    lights: &'static [([i16; 3], u8, u8)],
    nav_pts: &'static [([i16; 3], bool)],
    links: &'static [(u8, u8, u8)],
}

#[inline(never)]
fn spawn_template(
    arch: &mut ArchitectureWorld,
    origin: Vec3,
    yaw: f32,
    pal: &ArchPalette,
    tpl: &BuildingTemplate,
) {
    let mut b = BoxEmitter::begin(arch, origin, yaw, &ARCH_MATS, 0b001_1111, false);
    let cols = [&pal.wall, &pal.trim, &pal.floor, &pal.glow];
    b.emit_cm_table(0.0, 0.0, 1.0, tpl.parts, &cols);
    for &(pos, rad, inten10) in tpl.lights {
        b.light(
            [
                pos[0] as f32 * 0.01,
                pos[1] as f32 * 0.01,
                pos[2] as f32 * 0.01,
            ],
            rad as f32,
            pal.light_rgb,
            inten10 as f32 * 0.1,
        );
    }
    let mut nodes = [None; 16];
    for (i, &(pos, indoor)) in tpl.nav_pts.iter().enumerate() {
        nodes[i] = b.nav_pt(
            [
                pos[0] as f32 * 0.01,
                pos[1] as f32 * 0.01,
                pos[2] as f32 * 0.01,
            ],
            indoor,
        );
    }
    for &(a, c, w100) in tpl.links {
        b.link(nodes[a as usize], nodes[c as usize], w100 as f32 * 0.01);
    }
    b.finish();
}

/// Evaluates whether a footprint `(hx, hz)` at `(x, z, yaw)` is flat enough and clear of pads,
/// CP plinths, existing buildings, and (optionally) the central hover-tank lane.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn site_valid(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    x: f32,
    z: f32,
    yaw: f32,
    hx: f32,
    hz: f32,
    check_tank_lane: bool,
) -> Option<f32> {
    let r_bound = hx.hypot(hz);
    if map
        .landing_pads
        .iter()
        .any(|p| (x - p.x).hypot(z - p.z) < p.radius + r_bound + 6.0)
        || map
            .cps()
            .iter()
            .any(|c| (x - c.x).hypot(z - c.z) < 22.0 + r_bound * 0.65)
    {
        return None;
    }
    let p = Vec2::new(x, z);
    if check_tank_lane
        && map.corridors().iter().enumerate().any(|(ci, c)| {
            dist_point_to_segment_2d(p, c.a, c.b) < (if ci < 2 { 10.0 } else { 7.0 }) + hx.min(hz)
        })
    {
        return None;
    }
    if point_near_tank_lanes(map, p, 11.5 + r_bound) || arch.overlaps_rect(x, z, yaw, hx, hz, 3.0) {
        return None;
    }
    let (hc, h_min, h_max) = footprint_height_range(map, x, z, yaw, hx, hz);
    if h_max - h_min > 3.2 || map.terrain_normal(x, z).y < 0.78 {
        return None;
    }
    let dry_margin = if map.liquid_kind == crate::terrain_math::LiquidKind::Lava {
        2.4
    } else {
        1.5
    };
    if map.liquid_level.is_some_and(|ly| h_min < ly + dry_margin) {
        return None;
    }
    Some(hc.max(h_max - 0.28))
}

/// Strict site validation for Large-map extra CQC buildings.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn site_valid_extra(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    x: f32,
    z: f32,
    yaw: f32,
    hx: f32,
    hz: f32,
    max_buildings: usize,
) -> Option<f32> {
    let bound = 280.0 * map.map_size.outdoor_scale().max(1.0);
    if arch.buildings.len() >= max_buildings
        || arch.visuals.len() + 26 > MAX_ARCH_VISUALS
        || x.abs() > bound
        || z.abs() > bound
    {
        return None;
    }
    let r_bound = hx.hypot(hz);
    let center_id = map.center_cp_idx();
    if map
        .landing_pads
        .iter()
        .any(|p| (x - p.x).hypot(z - p.z) < p.radius + r_bound + 9.0)
        || map.cps().iter().any(|c| {
            let min_cp = if c.id == center_id {
                36.0 + r_bound
            } else {
                21.0 + r_bound
            };
            (x - c.x).hypot(z - c.z) < min_cp
        })
    {
        return None;
    }
    let p = Vec2::new(x, z);
    if map.corridors().iter().enumerate().any(|(ci, c)| {
        dist_point_to_segment_2d(p, c.a, c.b) < (if ci < 2 { 13.0 } else { 8.5 }) + hx.min(hz)
    }) || point_near_tank_lanes(map, p, 8.5 + r_bound)
        || arch.overlaps_rect(x, z, yaw, hx, hz, 3.2)
    {
        return None;
    }
    let (hc, h_min, h_max) = footprint_height_range(map, x, z, yaw, hx, hz);
    let max_cp_y = map
        .cps()
        .iter()
        .map(|c| c.target_height)
        .fold(f32::NEG_INFINITY, f32::max);
    if hc > max_cp_y + 14.0 || h_max - h_min > 1.85 || map.terrain_normal(x, z).y < 0.87 {
        return None;
    }
    let dry_margin = if map.liquid_kind == crate::terrain_math::LiquidKind::Lava {
        2.4
    } else {
        1.5
    };
    if map.liquid_level.is_some_and(|ly| h_min < ly + dry_margin) {
        return None;
    }
    Some(hc.max(h_max - 0.25))
}

const TPL_WALK_IN_BUNKER: BuildingTemplate = BuildingTemplate {
    parts: &[
        (S_DECK, C_FLOOR, [-920, -320, -720, 920, 12, 720]),
        (S_DECK, C_TRIM, [-940, 460, -740, 940, 518, 740]),
        (S_WALL, C_WALL, [-900, 0, -680, -480, 460, -590]),
        (S_WALL, C_WALL, [480, 0, -680, 900, 460, -590]),
        (S_TRIM, C_TRIM, [-60, 0, -680, 60, 460, -590]),
        (S_SILL, C_WALL, [-480, 0, -670, 480, 118, -600]),
        (S_TRIM, C_TRIM, [-920, 268, -700, 920, 460, -590]),
        (S_WALL, C_WALL, [-900, 0, -600, -810, 460, -200]),
        (S_WALL, C_WALL, [-900, 0, 200, -810, 460, 600]),
        (S_TRIM, C_TRIM, [-900, 355, -210, -810, 460, 210]),
        (S_WALL, C_WALL, [810, 0, -600, 900, 460, -200]),
        (S_WALL, C_WALL, [810, 0, 200, 900, 460, 600]),
        (S_TRIM, C_TRIM, [810, 355, -210, 900, 460, 210]),
        (S_WALL, C_WALL, [-900, 0, 590, -210, 460, 680]),
        (S_WALL, C_WALL, [210, 0, 590, 900, 460, 680]),
        (S_TRIM, C_TRIM, [-220, 355, 580, 220, 460, 690]),
        (S_TRIM, C_TRIM, [-135, 0, 30, 135, 460, 200]),
        (S_DECOR, C_WALL, [-920, 518, -720, 920, 585, -650]),
        (S_DECOR, C_WALL, [-920, 518, 650, 920, 585, 720]),
        (S_GLOW, C_GLOW, [-560, 446, -150, -220, 458, -110]),
        (S_GLOW, C_GLOW, [220, 446, -150, 560, 458, -110]),
        (S_GLOW, C_GLOW, [-190, 345, 672, 190, 360, 695]),
    ],
    lights: &[([0, 385, -80], 24, 36)],
    nav_pts: &[
        ([0, 12, -200], true),
        ([0, 12, 440], true),
        ([0, 0, 920], false),
        ([-580, 12, 0], true),
        ([-1140, 0, 0], false),
        ([580, 12, 0], true),
        ([1140, 0, 0], false),
    ],
    links: &[
        (0, 3, 90),
        (0, 5, 90),
        (3, 1, 90),
        (5, 1, 90),
        (1, 2, 90),
        (3, 4, 90),
        (5, 6, 90),
    ],
};

const TPL_COVERED_PASSAGE: BuildingTemplate = BuildingTemplate {
    parts: &[
        (S_DECK, C_FLOOR, [-420, -200, -1520, 420, 12, 1520]),
        (S_DECK, C_TRIM, [-430, 460, -1540, 430, 515, -520]),
        (S_DECK, C_TRIM, [-430, 460, -340, 430, 515, 340]),
        (S_DECK, C_TRIM, [-430, 460, 520, 430, 515, 1540]),
        (S_DECOR, C_TRIM, [-430, 472, -474, 430, 505, -446]),
        (S_DECOR, C_TRIM, [-430, 472, -414, 430, 505, -386]),
        (S_DECOR, C_TRIM, [-430, 472, 386, 430, 505, 414]),
        (S_DECOR, C_TRIM, [-430, 472, 446, 430, 505, 474]),
        (S_WALL, C_WALL, [-410, 0, -1500, -330, 460, -220]),
        (S_WALL, C_WALL, [-410, 0, 220, -330, 460, 1500]),
        (S_TRIM, C_TRIM, [-410, 355, -230, -330, 460, 230]),
        (S_WALL, C_WALL, [330, 0, -1500, 410, 460, -1140]),
        (S_SILL, C_WALL, [330, 0, -1140, 410, 118, -780]),
        (S_TRIM, C_TRIM, [330, 268, -1150, 410, 460, -770]),
        (S_WALL, C_WALL, [330, 0, -780, 410, 460, -220]),
        (S_WALL, C_WALL, [330, 0, 220, 410, 460, 780]),
        (S_SILL, C_WALL, [330, 0, 780, 410, 118, 1140]),
        (S_TRIM, C_TRIM, [330, 268, 770, 410, 460, 1150]),
        (S_WALL, C_WALL, [330, 0, 1140, 410, 460, 1500]),
        (S_TRIM, C_TRIM, [330, 355, -230, 410, 460, 230]),
        (S_TRIM, C_TRIM, [-420, 0, -1530, -220, 460, -1430]),
        (S_TRIM, C_TRIM, [220, 0, -1530, 420, 460, -1430]),
        (S_TRIM, C_TRIM, [-420, 360, -1530, 420, 520, -1430]),
        (S_GLOW, C_GLOW, [-200, 348, -1535, 200, 362, -1505]),
        (S_TRIM, C_TRIM, [-420, 0, 1430, -220, 460, 1530]),
        (S_TRIM, C_TRIM, [220, 0, 1430, 420, 460, 1530]),
        (S_TRIM, C_TRIM, [-420, 360, 1430, 420, 520, 1530]),
        (S_GLOW, C_GLOW, [-200, 348, 1505, 200, 362, 1535]),
        (S_TRIM, C_TRIM, [-330, 0, -740, -15, 460, -650]),
        (S_TRIM, C_TRIM, [15, 0, 650, 330, 460, 740]),
        (S_GLOW, C_GLOW, [-22, 446, -1280, 22, 458, -840]),
        (S_GLOW, C_GLOW, [-22, 446, -240, 22, 458, 240]),
        (S_GLOW, C_GLOW, [-22, 446, 840, 22, 458, 1280]),
    ],
    lights: &[([0, 385, -980], 22, 34), ([0, 385, 980], 22, 34)],
    nav_pts: &[
        ([0, 0, -1820], false),
        ([0, 12, -1200], true),
        ([160, 12, -690], true),
        ([0, 12, 0], true),
        ([-680, 0, 0], false),
        ([680, 0, 0], false),
        ([-160, 12, 690], true),
        ([0, 12, 1200], true),
        ([0, 0, 1820], false),
    ],
    links: &[
        (0, 1, 85),
        (1, 2, 85),
        (2, 3, 85),
        (3, 4, 90),
        (3, 5, 90),
        (3, 6, 85),
        (6, 7, 85),
        (7, 8, 85),
    ],
};

const TPL_ALLEY_COMPOUND: BuildingTemplate = BuildingTemplate {
    parts: &[
        (S_DECK, C_FLOOR, [-1120, -200, -1020, -220, 12, -220]),
        (S_DECK, C_TRIM, [-1130, 440, -1030, -210, 495, -210]),
        (S_WALL, C_WALL, [-1100, 0, -1000, -240, 440, -920]),
        (S_WALL, C_WALL, [-1100, 0, -920, -1020, 440, -240]),
        (S_WALL, C_WALL, [-1020, 0, -320, -820, 440, -240]),
        (S_WALL, C_WALL, [-460, 0, -320, -240, 440, -240]),
        (S_TRIM, C_TRIM, [-830, 345, -320, -450, 440, -240]),
        (S_WALL, C_WALL, [-320, 0, -920, -240, 440, -780]),
        (S_WALL, C_WALL, [-320, 0, -420, -240, 440, -240]),
        (S_TRIM, C_TRIM, [-320, 345, -790, -240, 440, -410]),
        (S_GLOW, C_GLOW, [-800, 428, -630, -520, 438, -590]),
        (S_DECK, C_FLOOR, [220, -200, 220, 1120, 12, 1020]),
        (S_DECK, C_TRIM, [210, 440, 210, 1130, 495, 1030]),
        (S_WALL, C_WALL, [240, 0, 920, 1100, 440, 1000]),
        (S_WALL, C_WALL, [1020, 0, 240, 1100, 440, 920]),
        (S_WALL, C_WALL, [240, 0, 240, 460, 440, 320]),
        (S_WALL, C_WALL, [820, 0, 240, 1020, 440, 320]),
        (S_TRIM, C_TRIM, [450, 345, 240, 830, 440, 320]),
        (S_WALL, C_WALL, [240, 0, 240, 320, 440, 420]),
        (S_WALL, C_WALL, [240, 0, 780, 320, 440, 920]),
        (S_TRIM, C_TRIM, [240, 345, 410, 320, 440, 790]),
        (S_GLOW, C_GLOW, [520, 428, 590, 800, 438, 630]),
        (S_DECK, C_FLOOR, [260, -200, -980, 1040, 12, -260]),
        (S_DECK, C_TRIM, [250, 430, -990, 1050, 482, -250]),
        (S_WALL, C_WALL, [260, 0, -980, 1040, 430, -900]),
        (S_WALL, C_WALL, [960, 0, -900, 1040, 430, -260]),
        (S_TRIM, C_TRIM, [270, 0, -350, 360, 430, -260]),
        (S_WALL, C_WALL, [-1040, 0, 260, -260, 260, 340]),
        (S_WALL, C_WALL, [-1040, 0, 340, -960, 260, 960]),
        (S_SILL, C_TRIM, [-580, 0, 560, -380, 130, 760]),
    ],
    lights: &[([-660, 370, -610], 18, 28), ([660, 370, 610], 18, 28)],
    nav_pts: &[
        ([0, 0, 0], false),
        ([0, 0, -1260], false),
        ([0, 0, 1260], false),
        ([-1320, 0, 0], false),
        ([1320, 0, 0], false),
        ([-640, 12, -600], true),
        ([-640, 0, -80], false),
        ([-80, 0, -600], false),
        ([640, 12, 600], true),
        ([640, 0, 80], false),
        ([80, 0, 600], false),
    ],
    links: &[
        (0, 1, 90),
        (0, 2, 90),
        (0, 3, 90),
        (0, 4, 90),
        (5, 6, 92),
        (5, 7, 92),
        (6, 3, 92),
        (6, 0, 92),
        (7, 1, 92),
        (7, 0, 92),
        (8, 9, 92),
        (8, 10, 92),
        (9, 4, 92),
        (9, 0, 92),
        (10, 2, 92),
        (10, 0, 92),
    ],
};

const TPL_CORNER_BASTION: BuildingTemplate = BuildingTemplate {
    parts: &[
        (S_DECK, C_FLOOR, [-660, -200, -520, 660, 12, 520]),
        (S_DECK, C_TRIM, [-680, 450, -540, 680, 505, 540]),
        (S_WALL, C_WALL, [-640, 0, -500, -320, 450, -420]),
        (S_WALL, C_WALL, [320, 0, -500, 640, 450, -420]),
        (S_SILL, C_WALL, [-320, 0, -490, 320, 118, -430]),
        (S_TRIM, C_TRIM, [-660, 268, -510, 660, 450, -420]),
        (S_WALL, C_WALL, [-640, 0, 420, -190, 450, 500]),
        (S_WALL, C_WALL, [190, 0, 420, 640, 450, 500]),
        (S_TRIM, C_TRIM, [-200, 350, 420, 200, 450, 500]),
        (S_WALL, C_WALL, [-640, 0, -420, -560, 450, -180]),
        (S_WALL, C_WALL, [-640, 0, 180, -560, 450, 420]),
        (S_TRIM, C_TRIM, [-640, 350, -190, -560, 450, 190]),
        (S_WALL, C_WALL, [560, 0, -420, 640, 450, -180]),
        (S_WALL, C_WALL, [560, 0, 180, 640, 450, 420]),
        (S_TRIM, C_TRIM, [560, 350, -190, 640, 450, 190]),
        (S_GLOW, C_GLOW, [-280, 438, -40, 280, 448, 0]),
    ],
    lights: &[([0, 370, 0], 20, 30)],
    nav_pts: &[
        ([0, 12, 0], true),
        ([0, 0, 760], false),
        ([-880, 0, 0], false),
        ([880, 0, 0], false),
    ],
    links: &[(0, 1, 90), (0, 2, 90), (0, 3, 90)],
};

const TPL_BREACH_GATE: BuildingTemplate = BuildingTemplate {
    parts: &[
        (S_TRIM, C_TRIM, [-1360, -180, -240, -1100, 760, 240]),
        (S_TRIM, C_TRIM, [1100, -180, -240, 1360, 760, 240]),
        (S_DECK, C_WALL, [-1380, 640, -260, 1380, 780, 260]),
        (S_GLOW, C_GLOW, [-1040, 626, -25, 1040, 638, 25]),
    ],
    lights: &[],
    nav_pts: &[],
    links: &[],
};

const TPL_COURTYARD_HOUSE: BuildingTemplate = BuildingTemplate {
    parts: &[
        (S_DECK, C_FLOOR, [-600, -280, -500, 600, 12, 500]),
        (S_DECK, C_TRIM, [-620, 420, -520, 620, 472, 520]),
        (S_WALL, C_WALL, [-590, 0, -490, -180, 420, -420]),
        (S_WALL, C_WALL, [180, 0, -490, 590, 420, -420]),
        (S_TRIM, C_TRIM, [-190, 335, -490, 190, 420, -420]),
        (S_WALL, C_WALL, [-590, 0, 420, -180, 420, 490]),
        (S_WALL, C_WALL, [180, 0, 420, 590, 420, 490]),
        (S_TRIM, C_TRIM, [-190, 335, 420, 190, 420, 490]),
        (S_WALL, C_WALL, [-590, 0, -420, -520, 420, 420]),
        (S_WALL, C_WALL, [520, 0, -420, 590, 420, -200]),
        (S_WALL, C_WALL, [520, 0, 200, 590, 420, 420]),
        (S_SILL, C_WALL, [525, 0, -200, 585, 118, 200]),
        (S_TRIM, C_TRIM, [520, 265, -210, 590, 420, 210]),
        (S_TRIM, C_TRIM, [-160, 0, -40, 120, 420, 40]),
        (S_DECOR, C_WALL, [-600, 472, -500, 600, 532, -445]),
        (S_DECOR, C_WALL, [-600, 472, 445, 600, 532, 500]),
        (S_GLOW, C_GLOW, [-220, 408, -220, 220, 418, -185]),
    ],
    lights: &[([0, 355, -140], 16, 25)],
    nav_pts: &[
        ([260, 12, 0], true),
        ([0, 0, -740], false),
        ([0, 0, 740], false),
    ],
    links: &[(1, 0, 90), (0, 2, 90)],
};

#[inline]
fn spawn_walk_in_bunker(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &ArchPalette) {
    spawn_template(arch, origin, yaw, pal, &TPL_WALK_IN_BUNKER);
}

#[inline]
fn spawn_covered_passage(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &ArchPalette) {
    spawn_template(arch, origin, yaw, pal, &TPL_COVERED_PASSAGE);
}

#[inline]
fn spawn_alley_compound(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &ArchPalette) {
    spawn_template(arch, origin, yaw, pal, &TPL_ALLEY_COMPOUND);
}

#[inline]
fn spawn_corner_bastion(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &ArchPalette) {
    spawn_template(arch, origin, yaw, pal, &TPL_CORNER_BASTION);
}

#[inline]
fn spawn_breach_gate(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &ArchPalette) {
    spawn_template(arch, origin, yaw, pal, &TPL_BREACH_GATE);
}

#[inline]
fn spawn_courtyard_house(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &ArchPalette) {
    spawn_template(arch, origin, yaw, pal, &TPL_COURTYARD_HOUSE);
}

/// Builds all seeded single-level indoor compounds, covered passageways, urban alleys,
/// and the precomputed `NavGraph` routing table for `map`, driven by unified `BuildingDensity` & `MapSize`.
#[inline(never)]
pub fn build_architecture(map: &MapSpec, _rng: &mut Rng) -> ArchitectureWorld {
    if map.is_indoor() {
        return super::floorplan::build_indoor_base(map);
    }
    let mut arch = ArchitectureWorld::default();
    let density = map.building_density;
    let map_size = map.map_size;
    let van_id = map.vanguard_home_cp();
    let dom_id = map.dominion_home_cp();
    let center_id = map.center_cp_idx();
    let cp0 = map.command_posts[van_id];
    let cp2 = map.command_posts[center_id];
    let cp4 = map.command_posts[dom_id];
    let axis_yaw = map.axis_yaw;
    let pal_neutral = biome_palette(map.biome, Faction::Neutral);
    let pal_van = biome_palette(map.biome, Faction::Vanguard);
    let pal_dom = biome_palette(map.biome, Faction::Dominion);

    let rot_uv = rot_xz;

    // Register all active Command Post nodes (0..cp_count) and corridor road stops FIRST;
    // explicit unobstructed corridor edges are verified right before global NavGraph stitching.
    for cp in map.cps() {
        let y = map.terrain_height(cp.x, cp.z);
        arch.nav
            .push_node(Vec3::new(cp.x, y, cp.z), Some(cp.id as u8), false);
    }
    let mut corr_chains: [([u16; 6], usize); crate::terrain_math::MAX_CORRIDORS] =
        [([0; 6], 0); crate::terrain_math::MAX_CORRIDORS];
    for (ci, c) in map.corridors().iter().enumerate() {
        let len = (c.b - c.a).length();
        let stops: &[f32] = if len > 360.0 {
            &[0.20, 0.40, 0.60, 0.80]
        } else if ci < 2 || len > 250.0 {
            &[0.25, 0.50, 0.75]
        } else {
            &[0.33, 0.67]
        };
        let mut chain = [0u16; 6];
        chain[0] = c.cp_a as u16;
        let mut clen = 1usize;
        for &t in stops {
            let pt = c.a.lerp(c.b, t);
            let y = map.terrain_height(pt.x, pt.y);
            if let Some(nid) = arch.nav.push_node(Vec3::new(pt.x, y, pt.y), None, false) {
                chain[clen] = nid;
                clen += 1;
            }
        }
        chain[clen] = c.cp_b as u16;
        clen += 1;
        corr_chains[ci] = (chain, clen);
    }

    // -------------------------------------------------------------------------
    // 1. Enterable Multi-Room Outpost Compounds (Mixed: every CP; Outdoor: 1..3 flank complexes)
    // -------------------------------------------------------------------------
    super::outpost::generate_outposts(map, &mut arch);

    // -------------------------------------------------------------------------
    // 2. Standalone Tactical Structures (scaled cleanly for compact arenas & clear of outposts)
    // -------------------------------------------------------------------------
    let _ = (cp0, cp4, &rot_uv, &pal_neutral, &pal_van, &pal_dom);
    let face_cp2 = |bx: f32, bz: f32| -> f32 { (bx - cp2.x).atan2(bz - cp2.z) };
    let clear_other_cps =
        |bx: f32, bz: f32, pad_r: f32| -> bool {
            let cps_ok = map.cps().iter().all(|c| {
                c.id == center_id || ((bx - c.x).powi(2) + (bz - c.z).powi(2)).sqrt() >= 26.0
            });
            let pads_ok = map.landing_pads.iter().all(|p| {
                ((bx - p.x).powi(2) + (bz - p.z).powi(2)).sqrt() >= p.radius + pad_r + 6.0
            });
            cps_ok && pads_ok
        };
    if density == BuildingDensity::Outdoor {
        // Outdoor: open-field CPs with light focal cover beside center CP + flank enterable complexes!
        for &(u, v) in &[(-24.0f32, -22.0f32), (24.0, 22.0)] {
            let (bx, bz) = rot_uv(cp2.x, cp2.z, u, v, axis_yaw);
            if clear_other_cps(bx, bz, 8.0)
                && let Some(by) = site_valid(map, &arch, bx, bz, face_cp2(bx, bz), 6.6, 5.2, false)
            {
                spawn_corner_bastion(
                    &mut arch,
                    Vec3::new(bx, by, bz),
                    face_cp2(bx, bz),
                    &pal_neutral,
                );
            }
        }
    } else {
        // Mixed: every CP already hosts an enterable 3x3..5x4 compound; add mid-corridor covered
        // passages, alley compounds, and flank bunkers strictly outside hover-tank lanes!
        let is_small = map_size == MapSize::Small;
        if map.archetype == MapArchetype::CanyonCitadel
            || map.archetype == MapArchetype::MountainPass
        {
            for &side in &[-1.0f32, 1.0] {
                let (gx, gz) = rot_uv(cp2.x, cp2.z, 0.0, side * 28.0, axis_yaw);
                let gate_p = Vec2::new(gx, gz);
                let clear_tanks = map
                    .tank_lanes
                    .iter()
                    .all(|lane| lane.iter().all(|&wp| (gate_p - wp).length() >= 18.0));
                if clear_other_cps(gx, gz, 14.0)
                    && clear_tanks
                    && !arch.overlaps_rect(gx, gz, axis_yaw, 13.6, 2.6, 2.5)
                    && map.terrain_normal(gx, gz).y >= 0.84
                {
                    let gy = map.terrain_height(gx, gz);
                    spawn_breach_gate(&mut arch, Vec3::new(gx, gy, gz), axis_yaw, &pal_neutral);
                }
            }
        }

        // Mid-Corridor CQC Zones (Walk-In Bunkers + Covered Passageways + Alley Compounds)
        let main_n = map.corridor_count.min(2);
        let mut spawned_bunker = false;
        for c_idx in 0..main_n {
            let c = map.corridors[c_idx];
            let dir = (c.b - c.a).normalize_or_zero();
            let perp = Vec2::new(-dir.y, dir.x);
            let dir_yaw = (-dir.x).atan2(-dir.y);
            let pal = if c_idx == 0 { &pal_van } else { &pal_dom };
            let sign = if c_idx == 0 { 1.0f32 } else { -1.0 };

            // Guarantee rotated Walk-In Command Bunker on flank of main lane 0, Covered Passage on lane 1
            if c_idx == 0 {
                for &t in &[0.50f32, 0.42, 0.58, 0.34, 0.66] {
                    for &lat in &[18.5f32, 23.0, -18.5, -23.0] {
                        let bp = c.a.lerp(c.b, t) + perp * (sign * lat);
                        if let Some(by) =
                            site_valid(map, &arch, bp.x, bp.y, dir_yaw, 9.2, 7.2, true)
                        {
                            spawn_walk_in_bunker(
                                &mut arch,
                                Vec3::new(bp.x, by, bp.y),
                                dir_yaw,
                                pal,
                            );
                            spawned_bunker = true;
                            break;
                        }
                    }
                    if spawned_bunker {
                        break;
                    }
                }
            } else {
                let pass_yaw = if sign > 0.0 { dir_yaw + PI } else { dir_yaw };
                let mut placed_pass = false;
                for &t in &[0.50f32, 0.42, 0.58, 0.35, 0.65] {
                    for &lat in &[17.5f32, 22.0, -17.5, -22.0] {
                        let p_mid = c.a.lerp(c.b, t) + perp * (sign * lat);
                        if let Some(py) =
                            site_valid(map, &arch, p_mid.x, p_mid.y, pass_yaw, 4.4, 15.2, true)
                        {
                            spawn_covered_passage(
                                &mut arch,
                                Vec3::new(p_mid.x, py, p_mid.y),
                                pass_yaw,
                                pal,
                            );
                            placed_pass = true;
                            break;
                        }
                    }
                    if placed_pass {
                        break;
                    }
                }
                if !placed_pass {
                    for &t in &[0.48f32, 0.56, 0.40] {
                        let bp = c.a.lerp(c.b, t) + perp * (sign * 19.5);
                        if let Some(by) =
                            site_valid(map, &arch, bp.x, bp.y, dir_yaw, 9.2, 7.2, true)
                        {
                            spawn_walk_in_bunker(
                                &mut arch,
                                Vec3::new(bp.x, by, bp.y),
                                dir_yaw,
                                pal,
                            );
                            spawned_bunker = true;
                            break;
                        }
                    }
                }
            }

            if !is_small {
                let mut placed_alley = false;
                for &t in &[0.50f32, 0.60, 0.40] {
                    let a_mid = c.a.lerp(c.b, t) - perp * (sign * 22.0);
                    if let Some(ay) =
                        site_valid(map, &arch, a_mid.x, a_mid.y, dir_yaw, 11.2, 10.2, true)
                    {
                        spawn_alley_compound(
                            &mut arch,
                            Vec3::new(a_mid.x, ay, a_mid.y),
                            dir_yaw,
                            pal,
                        );
                        placed_alley = true;
                        break;
                    }
                }
                if !placed_alley {
                    for &t in &[0.46f32, 0.54, 0.38] {
                        let bp = c.a.lerp(c.b, t) - perp * (sign * 20.0);
                        if let Some(by) =
                            site_valid(map, &arch, bp.x, bp.y, dir_yaw + PI, 9.2, 7.2, true)
                        {
                            spawn_walk_in_bunker(
                                &mut arch,
                                Vec3::new(bp.x, by, bp.y),
                                dir_yaw + PI,
                                pal,
                            );
                            spawned_bunker = true;
                            break;
                        }
                    }
                }
            }
        }
        // Fallback: guarantee >= 1 rotated Walk-In Command Bunker AND >= 6 buildings on every Mixed seed!
        let min_mixed_b = if is_small { 5usize } else { 6usize };
        if !spawned_bunker || arch.buildings.len() < min_mixed_b {
            let s = map.map_size.outdoor_scale();
            for &lat_m in &[20.0f32, -20.0, 27.0, -27.0, 34.0, -34.0] {
                for c in map.corridors() {
                    if spawned_bunker && arch.buildings.len() >= min_mixed_b {
                        break;
                    }
                    let dir = (c.b - c.a).normalize_or_zero();
                    let perp = Vec2::new(-dir.y, dir.x);
                    let dir_yaw = (-dir.x).atan2(-dir.y);
                    for &t in &[0.50f32, 0.36, 0.64] {
                        let bp = c.a.lerp(c.b, t) + perp * lat_m;
                        if !spawned_bunker {
                            if let Some(by) =
                                site_valid(map, &arch, bp.x, bp.y, dir_yaw, 9.2, 7.2, true)
                            {
                                spawn_walk_in_bunker(
                                    &mut arch,
                                    Vec3::new(bp.x, by, bp.y),
                                    dir_yaw,
                                    &pal_neutral,
                                );
                                spawned_bunker = true;
                                break;
                            }
                        } else if arch.buildings.len() < min_mixed_b
                            && let Some(by) =
                                site_valid(map, &arch, bp.x, bp.y, dir_yaw, 6.2, 5.2, true)
                        {
                            spawn_courtyard_house(
                                &mut arch,
                                Vec3::new(bp.x, by, bp.y),
                                dir_yaw,
                                &pal_neutral,
                            );
                            break;
                        }
                    }
                }
            }
            if !spawned_bunker || arch.buildings.len() < min_mixed_b {
                // Also try dry CP island skirts (critical for watery Archipelago & Caldera maps!)
                for cp in map.cps() {
                    if spawned_bunker && arch.buildings.len() >= min_mixed_b {
                        break;
                    }
                    for k in 0..12usize {
                        let a = (k as f32) * (crate::math::TAU / 12.0) + axis_yaw + 0.3;
                        for &d in &[30.0f32, 36.0, 44.0] {
                            let bx = cp.x + a.cos() * d;
                            let bz = cp.z + a.sin() * d;
                            let byaw = a + 0.4;
                            if !spawned_bunker {
                                if let Some(by) =
                                    site_valid(map, &arch, bx, bz, byaw, 9.2, 7.2, true)
                                {
                                    spawn_walk_in_bunker(
                                        &mut arch,
                                        Vec3::new(bx, by, bz),
                                        byaw,
                                        &pal_neutral,
                                    );
                                    spawned_bunker = true;
                                    break;
                                }
                            } else if arch.buildings.len() < min_mixed_b
                                && let Some(by) =
                                    site_valid(map, &arch, bx, bz, byaw, 6.2, 5.2, true)
                            {
                                spawn_courtyard_house(
                                    &mut arch,
                                    Vec3::new(bx, by, bz),
                                    byaw,
                                    &pal_neutral,
                                );
                                break;
                            }
                        }
                    }
                }
            }
            if !spawned_bunker || arch.buildings.len() < min_mixed_b {
                for &rm in &[0.45f32, 0.65, 0.85, 1.05, 1.25] {
                    if spawned_bunker && arch.buildings.len() >= min_mixed_b {
                        break;
                    }
                    let r = 120.0 * s * rm;
                    for k in 0..16usize {
                        if spawned_bunker && arch.buildings.len() >= min_mixed_b {
                            break;
                        }
                        let a = (k as f32) * (crate::math::TAU / 16.0) + axis_yaw + 0.25;
                        let bx = a.cos() * r;
                        let bz = a.sin() * r;
                        let byaw = a + 0.6;
                        if !spawned_bunker {
                            if let Some(by) = site_valid(map, &arch, bx, bz, byaw, 9.2, 7.2, true) {
                                spawn_walk_in_bunker(
                                    &mut arch,
                                    Vec3::new(bx, by, bz),
                                    byaw,
                                    &pal_neutral,
                                );
                                spawned_bunker = true;
                            }
                        } else if arch.buildings.len() < min_mixed_b
                            && let Some(by) = site_valid(map, &arch, bx, bz, byaw, 6.2, 5.2, true)
                        {
                            spawn_courtyard_house(
                                &mut arch,
                                Vec3::new(bx, by, bz),
                                byaw,
                                &pal_neutral,
                            );
                        }
                    }
                }
            }
            // Final slope-tolerant fallback for steep/watery CalderaBasin & Archipelago 4-CP maps:
            // places compact Courtyard Houses (-2.8m plinths) strictly clear of pads, CPs, tank lanes, and water.
            if arch.buildings.len() < min_mixed_b {
                let mut try_dry_house = |bx: f32, bz: f32, byaw: f32| {
                    if arch.buildings.len() >= min_mixed_b {
                        return;
                    }
                    let r_bound = 8.1f32;
                    let pads_ok = map
                        .landing_pads
                        .iter()
                        .all(|p| (bx - p.x).hypot(bz - p.z) >= p.radius + r_bound + 4.0);
                    let cps_ok = map
                        .cps()
                        .iter()
                        .all(|c| (bx - c.x).hypot(bz - c.z) >= 18.0 + r_bound);
                    if !pads_ok
                        || !cps_ok
                        || point_near_tank_lanes(map, Vec2::new(bx, bz), 6.5 + r_bound)
                        || arch.overlaps_rect(bx, bz, byaw, 6.2, 5.2, 2.5)
                    {
                        return;
                    }
                    let (hc, hmin, hmax) = footprint_height_range(map, bx, bz, 0.0, 5.5, 4.5);
                    if hmax - hmin > 5.2 || map.terrain_normal(bx, bz).y < 0.72 {
                        return;
                    }
                    if map.liquid_level.is_some_and(|ly| hmin < ly + 1.0) {
                        return;
                    }
                    spawn_courtyard_house(
                        &mut arch,
                        Vec3::new(bx, hc.max(hmax - 0.35), bz),
                        byaw,
                        &pal_neutral,
                    );
                };
                for cp in map.cps() {
                    for k in 0..16usize {
                        let a = (k as f32) * (crate::math::TAU / 16.0) + axis_yaw + 0.15;
                        for &d in &[28.0f32, 36.0, 46.0, 58.0] {
                            try_dry_house(cp.x + a.cos() * d, cp.z + a.sin() * d, a);
                        }
                    }
                }
                for c in map.corridors() {
                    let dir = (c.b - c.a).normalize_or_zero();
                    let perp = Vec2::new(-dir.y, dir.x);
                    let yaw = (-dir.x).atan2(-dir.y);
                    for &t in &[0.25f32, 0.40, 0.55, 0.70] {
                        for &lat in &[16.5f32, -16.5, 22.0, -22.0, 30.0, -30.0] {
                            let pt = c.a.lerp(c.b, t) + perp * lat;
                            try_dry_house(pt.x, pt.y, yaw);
                        }
                    }
                }
            }
        }

        // Flank corridors: Walk-In Command Bunkers & Compact Courtyard Houses
        let flank_end = map.corridor_count.min(match map_size {
            MapSize::Small => 4,
            MapSize::Medium => 6,
            MapSize::Large => 8,
        });
        for c_idx in main_n..flank_end {
            let c = map.corridors[c_idx];
            let dir = (c.b - c.a).normalize_or_zero();
            let perp = Vec2::new(-dir.y, dir.x);
            let dir_yaw = (-dir.x).atan2(-dir.y);
            let pal = if c_idx < 4 { &pal_van } else { &pal_dom };
            let side = if c_idx % 2 == 0 { 1.0f32 } else { -1.0 };
            for &lat in &[18.5f32, 23.0, -18.5] {
                let bp = c.a.lerp(c.b, 0.50) + perp * (side * lat);
                if let Some(by) = site_valid(map, &arch, bp.x, bp.y, dir_yaw, 6.2, 5.2, true) {
                    spawn_courtyard_house(&mut arch, Vec3::new(bp.x, by, bp.y), dir_yaw, pal);
                    break;
                }
            }
        }

        // Large-Map Mixed: populate flat corridor shoulders with extra compact CQC houses
        // (strict flatness `dh <= 1.2m, ny >= 0.90` guarantees zero slope-lip AI pinning!)
        if map_size == MapSize::Large {
            let cap = MAX_MIXED_LARGE_BUILDINGS;
            let mut extra_n = 0usize;
            for c_idx in 0..flank_end {
                if extra_n >= 4 {
                    break;
                }
                let c = map.corridors[c_idx];
                let dir = (c.b - c.a).normalize_or_zero();
                let perp = Vec2::new(-dir.y, dir.x);
                let dir_yaw = (-dir.x).atan2(-dir.y);
                let pal = if c_idx % 2 == 0 { &pal_van } else { &pal_dom };
                for (si, &t) in [0.32f32, 0.68].iter().enumerate() {
                    if extra_n >= 4 {
                        break;
                    }
                    let side = if (c_idx + si).is_multiple_of(2) {
                        1.0f32
                    } else {
                        -1.0
                    };
                    let yaw = if side > 0.0 { dir_yaw + PI } else { dir_yaw };
                    let pt = c.a.lerp(c.b, t) + perp * (side * 22.0);
                    if map.terrain_normal(pt.x, pt.y).y >= 0.90
                        && let Some(y) =
                            site_valid_extra(map, &arch, pt.x, pt.y, yaw, 6.2, 5.2, cap)
                    {
                        spawn_courtyard_house(&mut arch, Vec3::new(pt.x, y, pt.y), yaw, pal);
                        extra_n += 1;
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 5. Stitch Global NavGraph: link verified unobstructed corridor road chains + nearby nodes
    // -------------------------------------------------------------------------
    for &(chain, clen) in &corr_chains[..map.corridor_count] {
        for k in 0..clen.saturating_sub(1) {
            let a = chain[k];
            let b = chain[k + 1];
            let pa = arch.nav.nodes[a as usize].pos + Vec3::new(0.0, 0.72, 0.0);
            let pb = arch.nav.nodes[b as usize].pos + Vec3::new(0.0, 0.72, 0.0);
            let d = pa.distance(pb);
            if d > 1.0
                && arch
                    .raycast_padded(pa, (pb - pa) / d, d - 0.2, 0.55, true)
                    .is_none()
            {
                arch.nav.push_edge(a, b, 1.0);
            }
        }
    }
    let max_stitch_dist = 165.0;
    let n_nodes = arch.nav.nodes.len();
    for i in 0..n_nodes {
        if arch.nav.nodes[i].indoor {
            continue;
        }
        let pi_lo = arch.nav.nodes[i].pos + Vec3::new(0.0, 0.68, 0.0);
        let pi_hi = arch.nav.nodes[i].pos + Vec3::new(0.0, 1.55, 0.0);
        for j in (i + 1)..n_nodes {
            if arch.nav.nodes[j].indoor {
                continue;
            }
            let pj_lo = arch.nav.nodes[j].pos + Vec3::new(0.0, 0.68, 0.0);
            let pj_hi = arch.nav.nodes[j].pos + Vec3::new(0.0, 1.55, 0.0);
            let d = pi_lo.distance(pj_lo);
            if !(1.5..=max_stitch_dist).contains(&d) {
                continue;
            }
            let mid = pi_lo.lerp(pj_lo, 0.5);
            if map.terrain_height(mid.x, mid.z) > mid.y + 1.4 {
                continue;
            }
            let dir_lo = (pj_lo - pi_lo) / d;
            let dir_hi = (pj_hi - pi_hi) / d;
            // Stitch outdoor portals & corridor stops only when unobstructed at waist & head height
            if arch.raycast(pi_lo, dir_lo, d - 0.2, true).is_none()
                && arch.raycast(pi_hi, dir_hi, d - 0.2, true).is_none()
            {
                arch.nav.push_edge(i as u16, j as u16, 1.0);
            }
        }
    }
    arch.nav.build_routing_tables();

    arch
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain_math::MapOverrides;

    #[test]
    fn walk_in_bunker_doorways_window_slit_pillar_and_roof_ceiling_work() {
        let mut arch = ArchitectureWorld::default();
        let pal = biome_palette(BiomeId::RedCanyon, Faction::Vanguard);
        spawn_walk_in_bunker(&mut arch, Vec3::ZERO, 0.0, &pal);
        assert_eq!(arch.buildings.len(), 1);
        assert!(arch.buildings[0].is_roofed);
        assert!(!arch.lights.is_empty());

        // Walk cleanly through the rear 4.2m blast doorway (x=0, z=9 -> 4) without pushback
        for &z in &[8.5f32, 6.4, 4.4] {
            let p = Vec3::new(0.0, 0.12, z);
            assert!(
                !arch.overlaps_solid(p, 0.65, 1.85),
                "rear doorway must remain clear at z={z}"
            );
        }
        assert!(
            (arch.ground_floor_y(0.0, 0.0).unwrap_or(-99.0) - 0.12).abs() < 1e-3,
            "bunker must provide a flat interior ground floor deck at y=0.12"
        );

        // Solid wall & central interior corner pillar must block movement
        assert!(arch.overlaps_solid(Vec3::new(-8.5, 0.12, 4.0), 0.65, 1.85));
        assert!(arch.overlaps_solid(Vec3::new(0.0, 0.12, 1.1), 0.65, 1.85));

        // Front firing embrasure: LOS passes at eye height (1.6m), blocked at lintel (3.5m) & sill (0.6m)
        let eye_hit = arch.raycast(Vec3::new(-2.4, 1.6, -2.0), Vec3::NEG_Z, 8.0, false);
        assert!(
            eye_hit.is_none(),
            "eye-level LOS must pass through firing embrasure"
        );
        let lintel_hit = arch.raycast(Vec3::new(-2.4, 3.5, -2.0), Vec3::NEG_Z, 8.0, false);
        assert!(lintel_hit.is_some(), "upper lintel must block LOS");
        let sill_hit = arch.raycast(Vec3::new(-2.4, 0.6, -2.0), Vec3::NEG_Z, 8.0, true);
        assert!(sill_hit.is_some(), "waist-high sill must stop low shots");

        // Overhead roof ceiling clamp indoors, none outdoors
        assert!(
            (arch
                .ceiling_limit_y(Vec3::new(0.0, 0.12, -2.0), 0.65)
                .unwrap()
                - 4.6)
                .abs()
                < 1e-3
        );
        assert!(arch.is_indoors(Vec3::new(0.0, 0.12, -2.0)));
        assert!(!arch.is_indoors(Vec3::new(0.0, 0.12, 14.0)));
    }

    #[test]
    fn covered_passage_baffles_skylight_and_side_exits_work() {
        let mut arch = ArchitectureWorld::default();
        let pal = biome_palette(BiomeId::CryoTundra, Faction::Neutral);
        spawn_covered_passage(&mut arch, Vec3::ZERO, 0.0, &pal);

        // Straight end-to-end sightline at x=0, y=1.5 is broken by twin staggered baffles
        let straight = arch.raycast(Vec3::new(-1.0, 1.5, -14.0), Vec3::Z, 28.0, false);
        assert!(
            straight.is_some(),
            "staggered baffles must break long sniping lanes"
        );

        // Side breach exits (z=0, x=+-3.7) stay open for flanking infantry
        assert!(!arch.overlaps_solid(Vec3::new(3.7, 0.12, 0.0), 0.65, 1.85));
        assert!(!arch.overlaps_solid(Vec3::new(-3.7, 0.12, 0.0), 0.65, 1.85));

        // Roof shelters corridor segments while skylight slots open vertically at z = +-4.3
        assert!(arch.is_indoors(Vec3::new(0.0, 0.12, 0.0)));
        assert!(!arch.is_indoors(Vec3::new(0.0, 0.12, 4.3)));
    }

    #[test]
    fn all_five_archetypes_and_100_seeds_satisfy_architecture_invariants() {
        for seed in 1u64..=100 {
            let map = MapSpec::generate(seed, MapOverrides::default());
            let mut rng = Rng::from_seed(seed ^ 0xA4C1_7EC7);
            let arch = build_architecture(&map, &mut rng);

            let min_b = if map.cp_count <= 3 { 5 } else { 6 };
            assert!(
                arch.buildings.len() >= min_b,
                "seed {seed} ({:?}, {} CPs) produced only {} buildings",
                map.archetype,
                map.cp_count,
                arch.buildings.len()
            );
            assert!(
                arch.lights.len() >= 6,
                "seed {seed} must emit interior lights, got {}",
                arch.lights.len()
            );
            assert!(
                arch.visuals.iter().all(|v| v.model.is_finite()),
                "seed {seed} emitted non-finite visual matrix"
            );

            // Verify zero building walls intrude on landing pads, inner CP plinths, or AI tank lanes
            for pad in &map.landing_pads {
                let p = Vec3::new(pad.x, map.terrain_height(pad.x, pad.z), pad.z);
                assert!(
                    !arch.overlaps_solid(p, pad.radius * 0.75, 4.0),
                    "seed {seed} building intrudes on landing pad {}",
                    pad.name
                );
            }
            for cp in map.cps() {
                let p = Vec3::new(cp.x, map.terrain_height(cp.x, cp.z), cp.z);
                assert!(
                    !arch.overlaps_solid(p, 11.5, 4.0),
                    "seed {seed} building intrudes on CP {} capture plinth",
                    cp.id
                );
            }
            for lane in &map.tank_lanes {
                for &wp in lane {
                    let p = Vec3::new(wp.x, map.terrain_height(wp.x, wp.y), wp.y);
                    assert!(
                        !arch.overlaps_solid(p, 3.8, 3.2),
                        "seed {seed} ({:?}) building blocks hover-tank lane at {wp:?}",
                        map.archetype
                    );
                }
            }

            // Verify NavGraph routes cleanly from CP 0 to EVERY active CP (1..map.cp_count)
            for goal_cp in 1..map.cp_count {
                let mut cur = 0usize;
                let mut reached = false;
                for _ in 0..48 {
                    let hop = arch.nav.next_hop[cur][goal_cp];
                    assert_ne!(
                        hop,
                        u16::MAX,
                        "seed {seed} ({:?}) disconnected NavGraph from node {cur} -> CP {goal_cp}",
                        map.archetype
                    );
                    cur = hop as usize;
                    if arch.nav.nodes[cur].cp_id == Some(goal_cp as u8) {
                        reached = true;
                        break;
                    }
                }
                assert!(
                    reached,
                    "seed {seed} ({:?}) NavGraph failed to route CP 0 -> CP {goal_cp}",
                    map.archetype
                );
            }
        }
    }

    #[test]
    fn unified_modes_and_map_sizes_scale_buildings_cleanly() {
        let seeds: [u64; 10] = [1, 7, 13, 21, 42, 77, 108, 256, 512, 999];
        let mut out_sum = 0usize;
        let mut mix_s_sum = 0usize;
        let mut mix_m_sum = 0usize;
        let mut mix_l_sum = 0usize;

        for &seed in &seeds {
            let make_arch = |density: BuildingDensity, size: MapSize| -> ArchitectureWorld {
                let map = MapSpec::generate(
                    seed,
                    MapOverrides {
                        building_density: Some(density),
                        map_size: Some(size),
                        ..MapOverrides::default()
                    },
                );
                let mut rng = Rng::from_seed(seed ^ 0xD3A5_1710);
                let arch = ArchitectureWorld::generate(&map, &mut rng);
                assert!(arch.visuals.len() <= MAX_ARCH_VISUALS);
                arch
            };
            let a_out = make_arch(BuildingDensity::Outdoor, MapSize::Medium);
            let a_mix_s = make_arch(BuildingDensity::Mixed, MapSize::Small);
            let a_mix_m = make_arch(BuildingDensity::Mixed, MapSize::Medium);
            let a_mix_l = make_arch(BuildingDensity::Mixed, MapSize::Large);
            let a_in = make_arch(BuildingDensity::Indoor, MapSize::Medium);

            assert!(!a_out.is_indoor_base);
            assert!(!a_mix_m.is_indoor_base);
            assert!(a_in.is_indoor_base);
            assert!(
                a_out.buildings.len() < a_mix_m.buildings.len(),
                "seed {seed}: Outdoor ({}) must have fewer buildings than Mixed ({})",
                a_out.buildings.len(),
                a_mix_m.buildings.len()
            );
            out_sum += a_out.buildings.len();
            mix_s_sum += a_mix_s.buildings.len();
            mix_m_sum += a_mix_m.buildings.len();
            mix_l_sum += a_mix_l.buildings.len();
        }
        assert!(
            out_sum < mix_s_sum && mix_s_sum < mix_m_sum && mix_m_sum < mix_l_sum,
            "Avg building counts must scale Outdoor ({out_sum}) < Mixed-S ({mix_s_sum}) < Mixed-M ({mix_m_sum}) < Mixed-L ({mix_l_sum})"
        );
    }

    #[test]
    fn mixed_and_outdoor_across_map_sizes_satisfy_clearances_and_navgraph() {
        for &density in &[BuildingDensity::Outdoor, BuildingDensity::Mixed] {
            for &size in &MapSize::ALL {
                for arch_type in MapArchetype::ALL {
                    let seed = 42 + (arch_type as u64) * 19 + (size as u64) * 7;
                    let map = MapSpec::generate(
                        seed,
                        MapOverrides {
                            archetype: Some(arch_type),
                            building_density: Some(density),
                            map_size: Some(size),
                            ..MapOverrides::default()
                        },
                    );
                    let mut rng = Rng::from_seed(seed ^ 0x574F_524C);
                    let arch = ArchitectureWorld::generate(&map, &mut rng);

                    assert!(!arch.is_indoor_base);
                    assert!(arch.visuals.len() <= MAX_ARCH_VISUALS);
                    assert!(arch.visuals.iter().all(|v| v.model.is_finite()));

                    // 1. Starfighter landing pads strictly clear
                    for pad in &map.landing_pads {
                        let p = Vec3::new(pad.x, map.terrain_height(pad.x, pad.z), pad.z);
                        assert!(
                            !arch.overlaps_solid(p, pad.radius * 0.85, 4.5),
                            "{density:?}/{size:?}/{arch_type:?} building intrudes on landing pad {}",
                            pad.name
                        );
                    }

                    // 2. Inner CP plinth cores strictly clear (r = 11.5m open courtyard/plaza)
                    for cp in map.cps() {
                        let p = Vec3::new(cp.x, map.terrain_height(cp.x, cp.z), cp.z);
                        assert!(
                            !arch.overlaps_solid(p, 11.5, 4.0),
                            "{density:?}/{size:?}/{arch_type:?} building intrudes on CP {}",
                            cp.id
                        );
                    }

                    // 3. Hover-tank patrol lanes unobstructed
                    for lane in &map.tank_lanes {
                        for &wp in lane {
                            let p = Vec3::new(wp.x, map.terrain_height(wp.x, wp.y), wp.y);
                            assert!(
                                !arch.overlaps_solid(p, 3.8, 3.2),
                                "{density:?}/{size:?}/{arch_type:?} blocks tank lane at {wp:?}"
                            );
                        }
                    }

                    // 4. NavGraph routes cleanly from CP 0 to EVERY active CP
                    for goal_cp in 1..map.cp_count {
                        let mut cur = 0usize;
                        let mut reached = false;
                        for _ in 0..64 {
                            let hop = arch.nav.next_hop[cur][goal_cp];
                            assert_ne!(
                                hop,
                                u16::MAX,
                                "{density:?}/{size:?}/{arch_type:?} disconnected NavGraph 0->{goal_cp}"
                            );
                            cur = hop as usize;
                            if arch.nav.nodes[cur].cp_id == Some(goal_cp as u8) {
                                reached = true;
                                break;
                            }
                        }
                        assert!(
                            reached,
                            "{density:?}/{size:?}/{arch_type:?} NavGraph failed 0->{goal_cp}"
                        );
                    }
                }
            }
        }
    }
}
