//! Single-level procedural indoor architecture, local-frame OBB colliders, swept raycasts,
//! interior lighting, and precomputed portal `NavGraph` routing (PRD 018).

use crate::math::{Aabb, PI, Quat, Rng, Vec2, Vec3, clamp};
use crate::terrain_math::{BiomeId, BuildingDensity, MAX_CPS, MapArchetype, MapSpec};
use crate::types::{Faction, FloorplanRect, MeshId, PointLight, RenderInstance};

pub const MAX_NAV_NODES: usize = 254;
const MAX_DENSE_BUILDINGS: usize = 48;
const MAX_URBAN_BUILDINGS: usize = 84;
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
    pub edges: Vec<(u8, u8, f32)>,
    /// `next_hop[node_idx][cp_idx]` = next node index toward Command Post `cp_idx` (`u8::MAX` = none).
    pub next_hop: Vec<[u8; MAX_CPS]>,
    /// `dist_to_cp[node_idx][cp_idx]` = precomputed shortest-path cost to Command Post `cp_idx`.
    pub dist_to_cp: Vec<[f32; MAX_CPS]>,
}

impl NavGraph {
    fn push_node(&mut self, pos: Vec3, cp_id: Option<u8>, indoor: bool) -> Option<u8> {
        if self.nodes.len() >= MAX_NAV_NODES {
            return None;
        }
        let id = self.nodes.len() as u8;
        self.nodes.push(NavNode { pos, cp_id, indoor });
        Some(id)
    }

    pub(crate) fn push_node_pub(
        &mut self,
        pos: Vec3,
        cp_id: Option<u8>,
        indoor: bool,
    ) -> Option<u8> {
        self.push_node(pos, cp_id, indoor)
    }

    fn push_edge(&mut self, a: u8, b: u8, weight_scale: f32) {
        if a == b {
            return;
        }
        let (Some(na), Some(nb)) = (self.nodes.get(a as usize), self.nodes.get(b as usize)) else {
            return;
        };
        let d = na.pos.distance(nb.pos).max(1.0);
        self.edges.push((a, b, d * weight_scale));
    }

    pub(crate) fn push_edge_pub(&mut self, a: u8, b: u8, weight_scale: f32) {
        self.push_edge(a, b, weight_scale);
    }

    /// Runs up to `MAX_CPS` reverse Dijkstra sweeps (one per Command Post) in `< 0.15 ms`.
    #[inline(never)]
    pub fn build_routing_tables(&mut self) {
        let n = self.nodes.len().min(MAX_NAV_NODES);
        self.next_hop = vec![[u8::MAX; MAX_CPS]; n];
        self.dist_to_cp = vec![[f32::INFINITY; MAX_CPS]; n];
        if n == 0 {
            return;
        }

        let mut dist = [f32::INFINITY; MAX_NAV_NODES];
        let mut visited = [false; MAX_NAV_NODES];
        let mut parent = [u8::MAX; MAX_NAV_NODES];

        for cp in 0..MAX_CPS {
            let Some(goal) = self.nodes.iter().position(|nd| nd.cp_id == Some(cp as u8)) else {
                continue;
            };
            dist.fill(f32::INFINITY);
            visited.fill(false);
            parent.fill(u8::MAX);
            if let Some(slot) = dist.get_mut(goal) {
                *slot = 0.0;
            }
            if let Some(slot) = parent.get_mut(goal) {
                *slot = goal as u8;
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
                                *p_slot = u as u8;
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
        if hop == u8::MAX || hop as usize == best_idx {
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
    #[inline(never)]
    pub fn raycast(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_t: f32,
        include_window_sills: bool,
    ) -> Option<(f32, Vec3)> {
        let mut best_t = max_t;
        let mut best_n = Vec3::Y;
        let mut hit = false;

        for b in &self.buildings {
            if b.world_aabb.ray_intersect(origin, dir, best_t).is_none() {
                continue;
            }
            let lo = b.inv_rot.mul_vec3(origin - b.origin);
            let ld = b.inv_rot.mul_vec3(dir);
            let start = b.box_start as usize;
            let end = start + b.box_len as usize;
            let Some(boxes) = self.boxes.get(start..end) else {
                continue;
            };
            for bx in boxes {
                if bx.kind == ArchBoxKind::HangarShield
                    || (!include_window_sills && bx.kind == ArchBoxKind::WindowSlit)
                {
                    continue;
                }
                if let Some((t, ln)) = ray_aabb_with_normal(bx.min, bx.max, lo, ld, best_t)
                    && t < best_t
                {
                    best_t = t;
                    best_n = b.rot.mul_vec3(ln).normalize_or_zero();
                    hit = true;
                }
            }
        }
        // Test live Blast Door leaves (blocks shots, grenades, LOS & camera while closed/cycling)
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
        hit.then_some((best_t, best_n))
    }

    /// Swept raycast against all solid walls & sills padded horizontally by `pad_xz`
    /// so doorway-clearance queries honor infantry shoulder width.
    #[inline(never)]
    pub fn raycast_padded(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_t: f32,
        pad_xz: f32,
        include_window_sills: bool,
    ) -> Option<(f32, Vec3)> {
        let mut best_t = max_t;
        let mut best_n = Vec3::Y;
        let mut hit = false;
        let pad_v = Vec3::new(pad_xz, 0.0, pad_xz);

        for b in &self.buildings {
            let b_min = b.world_aabb.min - pad_v;
            let b_max = b.world_aabb.max + pad_v;
            if ray_aabb_with_normal(b_min, b_max, origin, dir, best_t).is_none() {
                continue;
            }
            let lo = b.inv_rot.mul_vec3(origin - b.origin);
            let ld = b.inv_rot.mul_vec3(dir);
            let start = b.box_start as usize;
            let end = start + b.box_len as usize;
            let Some(boxes) = self.boxes.get(start..end) else {
                continue;
            };
            for bx in boxes {
                if bx.kind == ArchBoxKind::FloorDeck
                    || bx.kind == ArchBoxKind::HangarShield
                    || (!include_window_sills && bx.kind == ArchBoxKind::WindowSlit)
                {
                    continue;
                }
                if let Some((t, ln)) =
                    ray_aabb_with_normal(bx.min - pad_v, bx.max + pad_v, lo, ld, best_t)
                {
                    let wn = b.rot.mul_vec3(ln).normalize_or_zero();
                    if t <= 1e-4 && dir.dot(wn) >= -0.15 {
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
        // straight to an interior node across a wall or doorway).
        let indoors = self.is_indoor_base || self.is_indoors(pos);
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
        if hop == u8::MAX || hop as usize == best_idx {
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
        if d_xz.length_sq() < 0.25 {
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

struct Palette {
    wall: [f32; 4],
    trim: [f32; 4],
    floor: [f32; 4],
    glow: [f32; 4],
    light_rgb: [f32; 3],
}

fn biome_palette(biome: BiomeId, faction: Faction) -> Palette {
    let base = match biome {
        BiomeId::RedCanyon => (
            [0.74, 0.66, 0.56, 1.0],
            [0.34, 0.33, 0.35, 1.0],
            [0.44, 0.42, 0.40, 1.0],
            [1.0, 0.72, 0.34, 1.0],
        ),
        BiomeId::CryoTundra => (
            [0.72, 0.78, 0.84, 1.0],
            [0.28, 0.34, 0.42, 1.0],
            [0.40, 0.45, 0.52, 1.0],
            [0.32, 0.88, 1.0, 1.0],
        ),
        BiomeId::VolcanicAsh => (
            [0.30, 0.28, 0.30, 1.0],
            [0.18, 0.16, 0.18, 1.0],
            [0.24, 0.23, 0.25, 1.0],
            [1.0, 0.48, 0.14, 1.0],
        ),
        BiomeId::VerdantHigh => (
            [0.76, 0.75, 0.70, 1.0],
            [0.36, 0.39, 0.38, 1.0],
            [0.48, 0.49, 0.47, 1.0],
            [0.98, 0.88, 0.54, 1.0],
        ),
        BiomeId::DuskSaltFlat => (
            [0.74, 0.68, 0.66, 1.0],
            [0.38, 0.26, 0.28, 1.0],
            [0.46, 0.42, 0.44, 1.0],
            [1.0, 0.54, 0.34, 1.0],
        ),
    };
    let (wall_shift, glow) = match faction {
        Faction::Vanguard => ([0.95, 1.00, 1.06], [0.28, 0.84, 1.0, 1.0]),
        Faction::Dominion => ([1.02, 0.92, 0.94], [1.0, 0.38, 0.26, 1.0]),
        Faction::Neutral => ([1.0, 1.0, 1.0], base.3),
    };
    let wall = [
        clamp(base.0[0] * wall_shift[0], 0.12, 0.90),
        clamp(base.0[1] * wall_shift[1], 0.12, 0.90),
        clamp(base.0[2] * wall_shift[2], 0.12, 0.90),
        1.0,
    ];
    Palette {
        wall,
        trim: base.1,
        floor: base.2,
        glow,
        light_rgb: [glow[0], glow[1], glow[2]],
    }
}

struct BuildingBuilder<'a> {
    world: &'a mut ArchitectureWorld,
    origin: Vec3,
    yaw: f32,
    rot: Quat,
    box_start: usize,
    aabb_min: Vec3,
    aabb_max: Vec3,
    is_roofed: bool,
}

impl<'a> BuildingBuilder<'a> {
    fn begin(world: &'a mut ArchitectureWorld, origin: Vec3, yaw: f32) -> Self {
        Self {
            box_start: world.boxes.len(),
            world,
            origin,
            yaw,
            rot: Quat::from_rotation_y(yaw),
            aabb_min: Vec3::splat(f32::INFINITY),
            aabb_max: Vec3::splat(f32::NEG_INFINITY),
            is_roofed: false,
        }
    }

    #[inline(never)]
    fn add_part(
        &mut self,
        min: [f32; 3],
        max: [f32; 3],
        kind: Option<ArchBoxKind>,
        color: [f32; 4],
        material: [f32; 4],
        cast_shadow: bool,
    ) {
        let bmin = Vec3::from_array(min);
        let bmax = Vec3::from_array(max);
        let lc = (bmin + bmax) * 0.5;
        let scale = bmax - bmin;
        let wpos = self.origin + self.rot.mul_vec3(lc);

        if let Some(k) = kind {
            if k == ArchBoxKind::FloorDeck && bmin.y >= 2.0 {
                self.is_roofed = true;
            }
            self.world.boxes.push(ArchBox {
                min: bmin,
                max: bmax,
                kind: k,
            });
            let (s, c) = self.yaw.sin_cos();
            let (ca, sa) = (c.abs(), s.abs());
            let half = scale * 0.5;
            let wh = Vec3::new(ca * half.x + sa * half.z, half.y, sa * half.x + ca * half.z);
            self.aabb_min = self.aabb_min.min(wpos - wh);
            self.aabb_max = self.aabb_max.max(wpos + wh);
        }

        self.world.visuals.push(RenderInstance::new(
            MeshId::Cube,
            crate::math::Mat4::from_scale_rotation_translation(scale, self.rot, wpos),
            color,
            material,
            cast_shadow,
        ));
    }

    fn wall(&mut self, min: [f32; 3], max: [f32; 3], col: [f32; 4]) {
        self.add_part(
            min,
            max,
            Some(ArchBoxKind::SolidWall),
            col,
            [0.28, 0.58, 0.0, 2.0],
            true,
        );
    }

    fn trim_wall(&mut self, min: [f32; 3], max: [f32; 3], col: [f32; 4]) {
        self.add_part(
            min,
            max,
            Some(ArchBoxKind::SolidWall),
            col,
            [0.52, 0.42, 0.0, 2.0],
            true,
        );
    }

    fn sill(&mut self, min: [f32; 3], max: [f32; 3], col: [f32; 4]) {
        self.add_part(
            min,
            max,
            Some(ArchBoxKind::WindowSlit),
            col,
            [0.34, 0.54, 0.0, 2.0],
            true,
        );
    }

    fn deck(&mut self, min: [f32; 3], max: [f32; 3], col: [f32; 4]) {
        self.add_part(
            min,
            max,
            Some(ArchBoxKind::FloorDeck),
            col,
            [0.34, 0.54, 0.0, 2.0],
            true,
        );
    }

    fn decor(&mut self, min: [f32; 3], max: [f32; 3], col: [f32; 4], mat: [f32; 4], shadow: bool) {
        self.add_part(min, max, None, col, mat, shadow);
    }

    fn light(&mut self, local: [f32; 3], radius: f32, rgb: [f32; 3], intensity: f32) {
        let wp = self.origin + self.rot.mul_vec3(Vec3::from_array(local));
        self.world
            .lights
            .push(PointLight::new(wp, radius, rgb, intensity));
    }

    fn nav_pt(&mut self, local: [f32; 3], indoor: bool) -> Option<u8> {
        let wp = self.origin + self.rot.mul_vec3(Vec3::from_array(local));
        self.world.nav.push_node(wp, None, indoor)
    }

    fn link(&mut self, a: Option<u8>, b: Option<u8>, weight_scale: f32) {
        if let (Some(ia), Some(ib)) = (a, b) {
            self.world.nav.push_edge(ia, ib, weight_scale);
        }
    }

    fn finish(self) {
        let box_len = (self.world.boxes.len() - self.box_start) as u16;
        if box_len == 0 {
            return;
        }
        self.world.buildings.push(BuildingInstance {
            origin: self.origin,
            yaw: self.yaw,
            rot: self.rot,
            inv_rot: Quat::from_rotation_y(-self.yaw),
            world_aabb: Aabb::new(self.aabb_min, self.aabb_max),
            box_start: self.box_start as u16,
            box_len,
            is_roofed: self.is_roofed,
        });
    }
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
    let r_bound = (hx * hx + hz * hz).sqrt();
    for pad in &map.landing_pads {
        let d = ((x - pad.x).powi(2) + (z - pad.z).powi(2)).sqrt();
        if d < pad.radius + r_bound + 6.0 {
            return None;
        }
    }
    for cp in map.cps() {
        let d = ((x - cp.x).powi(2) + (z - cp.z).powi(2)).sqrt();
        if d < 14.5 + r_bound * 0.55 {
            return None;
        }
    }
    if check_tank_lane {
        // Preserve >= 22 m unobstructed main hover-tank thoroughfare & clear flank corridor centerlines
        for (ci, c) in map.corridors().iter().enumerate() {
            let ab = c.b - c.a;
            let len_sq = ab.length_sq().max(1.0);
            let p = Vec2::new(x, z);
            let t = clamp((p - c.a).dot(ab) / len_sq, 0.0, 1.0);
            let d = (p - (c.a + ab * t)).length();
            let min_c = if ci < 2 { 12.0 } else { 7.5 };
            if d < min_c + hx.min(hz) {
                return None;
            }
        }
    }
    let p_lane = Vec2::new(x, z);
    for lane in &map.tank_lanes {
        for &wp in lane {
            if (p_lane - wp).length() < 6.5 + r_bound {
                return None;
            }
        }
    }
    if arch.overlaps_footprint(x, z, r_bound * 0.65) {
        return None;
    }

    let (s, c) = yaw.sin_cos();
    let hc = map.terrain_height(x, z);
    let mut h_min = hc;
    let mut h_max = hc;
    for &(lx, lz) in &[(-hx, -hz), (hx, -hz), (-hx, hz), (hx, hz)] {
        let wx = x + lx * c + lz * s;
        let wz = z - lx * s + lz * c;
        let h = map.terrain_height(wx, wz);
        h_min = h_min.min(h);
        h_max = h_max.max(h);
    }
    if h_max - h_min > 2.25 || map.terrain_normal(x, z).y < 0.84 {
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
    // Anchor floor slightly above center/high corner (foundation plinths reach -2.0m into ground)
    Some(hc.max(h_max - 0.28))
}

/// Strict site validation for `Dense` & `Urban` procedural expansions:
/// enforces generous landing pad approach clearance, CP capture/spawn rings, full hover-tank
/// patrol-loop clearance, exact non-overlapping footprints with `>= 3.2 m` alley gaps, and
/// hard building/visual caps for sustained high-FPS Metal rendering.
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
    if arch.buildings.len() >= max_buildings || arch.visuals.len() + 26 > MAX_ARCH_VISUALS {
        return None;
    }
    if x.abs() > 540.0 || z.abs() > 540.0 {
        return None;
    }
    let r_bound = (hx * hx + hz * hz).sqrt();
    for pad in &map.landing_pads {
        let d = ((x - pad.x).powi(2) + (z - pad.z).powi(2)).sqrt();
        if d < pad.radius + r_bound + 9.0 {
            return None;
        }
    }
    let center_id = map.center_cp_idx();
    for cp in map.cps() {
        let d = ((x - cp.x).powi(2) + (z - cp.z).powi(2)).sqrt();
        let min_cp = if cp.id == center_id {
            36.0 + r_bound
        } else {
            21.0 + r_bound
        };
        if d < min_cp {
            return None;
        }
    }
    let p = Vec2::new(x, z);
    // Preserve >= 24 m central main-corridor hover-tank thoroughfare & clear flank corridor centerlines
    for (ci, c) in map.corridors().iter().enumerate() {
        let ab = c.b - c.a;
        let len_sq = ab.length_sq().max(1.0);
        let t = clamp((p - c.a).dot(ab) / len_sq, 0.0, 1.0);
        let min_clear = if ci < 2 { 13.0 } else { 8.5 };
        if (p - (c.a + ab * t)).length() < min_clear + hx.min(hz) {
            return None;
        }
    }
    // Preserve unobstructed AI hover-tank patrol loops (`map.tank_lanes`)
    for lane in &map.tank_lanes {
        for k in 0..lane.len() {
            let a = lane[k];
            let b = lane[(k + 1) % lane.len()];
            let ab = b - a;
            let len_sq = ab.length_sq().max(1.0);
            let t = clamp((p - a).dot(ab) / len_sq, 0.0, 1.0);
            if (p - (a + ab * t)).length() < 8.5 + r_bound {
                return None;
            }
        }
    }
    if arch.overlaps_rect(x, z, yaw, hx, hz, 3.2) {
        return None;
    }

    let (s, c) = yaw.sin_cos();
    let hc = map.terrain_height(x, z);
    let max_cp_y = map
        .cps()
        .iter()
        .map(|cp| cp.target_height)
        .fold(f32::NEG_INFINITY, f32::max);
    if hc > max_cp_y + 14.0 {
        return None;
    }
    let mut h_min = hc;
    let mut h_max = hc;
    for &(lx, lz) in &[(-hx, -hz), (hx, -hz), (-hx, hz), (hx, hz)] {
        let wx = x + lx * c + lz * s;
        let wz = z - lx * s + lz * c;
        let h = map.terrain_height(wx, wz);
        h_min = h_min.min(h);
        h_max = h_max.max(h);
    }
    if h_max - h_min > 2.75 || map.terrain_normal(x, z).y < 0.81 {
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

/// Module 1: Walk-In Command Bunker (`18m x 14m`, ceiling `4.6m`) with front firing embrasure,
/// 3 wide blast doorways, interior corner pillar, roof shelter, and interior lighting.
#[inline(never)]
fn spawn_walk_in_bunker(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &Palette) {
    let mut b = BuildingBuilder::begin(arch, origin, yaw);
    let glow_mat = [0.0, 0.9, 2.5, 3.0];

    // Floor slab & overhanging armored roof deck
    b.deck([-9.2, -2.0, -7.2], [9.2, 0.12, 7.2], pal.floor);
    b.deck([-9.4, 4.6, -7.4], [9.4, 5.18, 7.4], pal.trim);

    // Front wall (-Z) with twin wide firing embrasures (`WindowSlit`)
    b.wall([-9.0, 0.0, -6.8], [-4.8, 4.6, -5.9], pal.wall);
    b.wall([4.8, 0.0, -6.8], [9.0, 4.6, -5.9], pal.wall);
    b.trim_wall([-0.6, 0.0, -6.8], [0.6, 4.6, -5.9], pal.trim);
    b.sill([-4.8, 0.0, -6.7], [4.8, 1.18, -6.0], pal.wall);
    b.trim_wall([-9.2, 2.68, -7.0], [9.2, 4.6, -5.9], pal.trim);

    // Left & Right side walls with wide 4.0m breach doorways (`z in -2.0..+2.0`)
    for &sx in &[-1.0f32, 1.0] {
        let (x0, x1) = if sx < 0.0 { (-9.0, -8.1) } else { (8.1, 9.0) };
        b.wall([x0, 0.0, -6.0], [x1, 4.6, -2.0], pal.wall);
        b.wall([x0, 0.0, 2.0], [x1, 4.6, 6.0], pal.wall);
        b.trim_wall([x0, 3.55, -2.1], [x1, 4.6, 2.1], pal.trim);
    }

    // Rear wall (+Z) with 4.2m blast doorway (`x in -2.1..+2.1`)
    b.wall([-9.0, 0.0, 5.9], [-2.1, 4.6, 6.8], pal.wall);
    b.wall([2.1, 0.0, 5.9], [9.0, 4.6, 6.8], pal.wall);
    b.trim_wall([-2.2, 3.55, 5.8], [2.2, 4.6, 6.9], pal.trim);

    // Central interior corner-break cover column
    b.trim_wall([-1.35, 0.0, 0.3], [1.35, 4.6, 2.0], pal.trim);

    // Rooftop crenelated parapet visual trim + glowing ceiling & doorway strips
    b.decor(
        [-9.2, 5.18, -7.2],
        [9.2, 5.85, -6.5],
        pal.wall,
        [0.32, 0.56, 0.0, 2.0],
        true,
    );
    b.decor(
        [-9.2, 5.18, 6.5],
        [9.2, 5.85, 7.2],
        pal.wall,
        [0.32, 0.56, 0.0, 2.0],
        true,
    );
    b.decor(
        [-5.6, 4.46, -1.5],
        [-2.2, 4.58, -1.1],
        pal.glow,
        glow_mat,
        false,
    );
    b.decor(
        [2.2, 4.46, -1.5],
        [5.6, 4.58, -1.1],
        pal.glow,
        glow_mat,
        false,
    );
    b.decor(
        [-1.9, 3.45, 6.72],
        [1.9, 3.60, 6.95],
        pal.glow,
        glow_mat,
        false,
    );
    b.light([0.0, 3.85, -0.8], 24.0, pal.light_rgb, 3.6);

    // NavGraph doorway portals & interior corner waypoints
    let c_in = b.nav_pt([0.0, 0.12, -2.0], true);
    let r_in = b.nav_pt([0.0, 0.12, 4.4], true);
    let r_out = b.nav_pt([0.0, 0.0, 9.2], false);
    let l_in = b.nav_pt([-5.8, 0.12, 0.0], true);
    let l_out = b.nav_pt([-11.4, 0.0, 0.0], false);
    let rt_in = b.nav_pt([5.8, 0.12, 0.0], true);
    let rt_out = b.nav_pt([11.4, 0.0, 0.0], false);
    b.link(c_in, l_in, 0.9);
    b.link(c_in, rt_in, 0.9);
    b.link(l_in, r_in, 0.9);
    b.link(rt_in, r_in, 0.9);
    b.link(r_in, r_out, 0.9);
    b.link(l_in, l_out, 0.9);
    b.link(rt_in, rt_out, 0.9);

    b.finish();
}

/// Module 2: Covered Tactical Passageway (`30m x 8m`, ceiling `4.6m`) with twin staggered 90-deg
/// interior bulkhead baffles, side breach exits, skylit roof ribs, and glowing guide strips.
#[inline(never)]
fn spawn_covered_passage(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &Palette) {
    let mut b = BuildingBuilder::begin(arch, origin, yaw);
    let glow_mat = [0.0, 0.9, 2.5, 3.0];

    // Embedded floor deck across full 30m length
    b.deck([-4.2, -2.0, -15.2], [4.2, 0.12, 15.2], pal.floor);

    // Skylit 3-segment roof deck (2 narrow 1.8m sunlight louver slots over interior corners!)
    b.deck([-4.3, 4.6, -15.4], [4.3, 5.15, -5.2], pal.trim);
    b.deck([-4.3, 4.6, -3.4], [4.3, 5.15, 3.4], pal.trim);
    b.deck([-4.3, 4.6, 5.2], [4.3, 5.15, 15.4], pal.trim);
    // Overhead structural louver ribs across the two skylight gaps
    for &rz in &[-4.6f32, -4.0, 4.0, 4.6] {
        b.decor(
            [-4.3, 4.72, rz - 0.14],
            [4.3, 5.05, rz + 0.14],
            pal.trim,
            [0.5, 0.4, 0.0, 2.0],
            true,
        );
    }

    // Left & Right corridor walls with twin 4.4m central side breach exits (`z in -2.2..+2.2`)
    for &sx in &[-1.0f32, 1.0] {
        let (x0, x1) = if sx < 0.0 { (-4.1, -3.3) } else { (3.3, 4.1) };
        if sx > 0.0 {
            // Battlefield-facing side gets firing embrasure windows between solid piers
            b.wall([x0, 0.0, -15.0], [x1, 4.6, -11.4], pal.wall);
            b.sill([x0, 0.0, -11.4], [x1, 1.18, -7.8], pal.wall);
            b.trim_wall([x0, 2.68, -11.5], [x1, 4.6, -7.7], pal.trim);
            b.wall([x0, 0.0, -7.8], [x1, 4.6, -2.2], pal.wall);
            b.wall([x0, 0.0, 2.2], [x1, 4.6, 7.8], pal.wall);
            b.sill([x0, 0.0, 7.8], [x1, 1.18, 11.4], pal.wall);
            b.trim_wall([x0, 2.68, 7.7], [x1, 4.6, 11.5], pal.trim);
            b.wall([x0, 0.0, 11.4], [x1, 4.6, 15.0], pal.wall);
        } else {
            b.wall([x0, 0.0, -15.0], [x1, 4.6, -2.2], pal.wall);
            b.wall([x0, 0.0, 2.2], [x1, 4.6, 15.0], pal.wall);
        }
        b.trim_wall([x0, 3.55, -2.3], [x1, 4.6, 2.3], pal.trim);
    }

    // End blast-portal arch frames (`4.4m` clear portal opening at z = +-15)
    for &sz in &[-1.0f32, 1.0] {
        let (z0, z1) = if sz < 0.0 {
            (-15.3, -14.3)
        } else {
            (14.3, 15.3)
        };
        b.trim_wall([-4.2, 0.0, z0], [-2.2, 4.6, z1], pal.trim);
        b.trim_wall([2.2, 0.0, z0], [4.2, 4.6, z1], pal.trim);
        b.trim_wall([-4.2, 3.6, z0], [4.2, 5.2, z1], pal.trim);
        b.decor(
            [-2.0, 3.48, sz * 15.05],
            [2.0, 3.62, sz * 15.35],
            pal.glow,
            glow_mat,
            false,
        );
    }

    // Two staggered 90-degree interior bulkhead baffles (eliminates long sniping; creates corners!)
    b.trim_wall([-3.3, 0.0, -7.4], [-0.15, 4.6, -6.5], pal.trim);
    b.trim_wall([0.15, 0.0, 6.5], [3.3, 4.6, 7.4], pal.trim);

    // Interior ceiling glow bars + 2 warm/faction point lights
    b.decor(
        [-0.22, 4.46, -12.8],
        [0.22, 4.58, -8.4],
        pal.glow,
        glow_mat,
        false,
    );
    b.decor(
        [-0.22, 4.46, -2.4],
        [0.22, 4.58, 2.4],
        pal.glow,
        glow_mat,
        false,
    );
    b.decor(
        [-0.22, 4.46, 8.4],
        [0.22, 4.58, 12.8],
        pal.glow,
        glow_mat,
        false,
    );
    b.light([0.0, 3.85, -9.8], 22.0, pal.light_rgb, 3.4);
    b.light([0.0, 3.85, 9.8], 22.0, pal.light_rgb, 3.4);

    // NavGraph: full sheltered flank traversal + side exits (0.85x tactical preference weight!)
    let s_out = b.nav_pt([0.0, 0.0, -18.2], false);
    let s_in = b.nav_pt([0.0, 0.12, -12.0], true);
    let b1 = b.nav_pt([1.6, 0.12, -6.9], true);
    let mid = b.nav_pt([0.0, 0.12, 0.0], true);
    let side_l = b.nav_pt([-6.8, 0.0, 0.0], false);
    let side_r = b.nav_pt([6.8, 0.0, 0.0], false);
    let b2 = b.nav_pt([-1.6, 0.12, 6.9], true);
    let n_in = b.nav_pt([0.0, 0.12, 12.0], true);
    let n_out = b.nav_pt([0.0, 0.0, 18.2], false);
    b.link(s_out, s_in, 0.85);
    b.link(s_in, b1, 0.85);
    b.link(b1, mid, 0.85);
    b.link(mid, side_l, 0.90);
    b.link(mid, side_r, 0.90);
    b.link(mid, b2, 0.85);
    b.link(b2, n_in, 0.85);
    b.link(n_in, n_out, 0.85);

    b.finish();
}

/// Module 3: Urban Alley Compound (`22m x 20m`) — 2 walk-in corner rooms + open-corner pavilion
/// + L-wall courtyard around a crisp 4-way intersecting street alley (`5.0m` wide).
#[inline(never)]
fn spawn_alley_compound(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &Palette) {
    let mut b = BuildingBuilder::begin(arch, origin, yaw);
    let glow_mat = [0.0, 0.9, 2.5, 3.0];

    // NW Walk-In Corner Room (`x: -11..-2.4, z: -10..-2.4`) with S & E street doorways
    b.deck([-11.2, -2.0, -10.2], [-2.2, 0.12, -2.2], pal.floor);
    b.deck([-11.3, 4.4, -10.3], [-2.1, 4.95, -2.1], pal.trim);
    b.wall([-11.0, 0.0, -10.0], [-2.4, 4.4, -9.2], pal.wall); // N solid
    b.wall([-11.0, 0.0, -9.2], [-10.2, 4.4, -2.4], pal.wall); // W solid
    // S wall with 3.6m door (`x: -8.2..-4.6`)
    b.wall([-10.2, 0.0, -3.2], [-8.2, 4.4, -2.4], pal.wall);
    b.wall([-4.6, 0.0, -3.2], [-2.4, 4.4, -2.4], pal.wall);
    b.trim_wall([-8.3, 3.45, -3.2], [-4.5, 4.4, -2.4], pal.trim);
    // E wall with 3.6m alley door (`z: -7.8..-4.2`)
    b.wall([-3.2, 0.0, -9.2], [-2.4, 4.4, -7.8], pal.wall);
    b.wall([-3.2, 0.0, -4.2], [-2.4, 4.4, -2.4], pal.wall);
    b.trim_wall([-3.2, 3.45, -7.9], [-2.4, 4.4, -4.1], pal.trim);
    b.decor(
        [-8.0, 4.28, -6.3],
        [-5.2, 4.38, -5.9],
        pal.glow,
        glow_mat,
        false,
    );
    b.light([-6.6, 3.7, -6.1], 18.0, pal.light_rgb, 2.8);

    // SE Walk-In Corner Room (`x: +2.4..+11.0, z: +2.4..+10.0`) with N & W street doorways
    b.deck([2.2, -2.0, 2.2], [11.2, 0.12, 10.2], pal.floor);
    b.deck([2.1, 4.4, 2.1], [11.3, 4.95, 10.3], pal.trim);
    b.wall([2.4, 0.0, 9.2], [11.0, 4.4, 10.0], pal.wall); // S solid
    b.wall([10.2, 0.0, 2.4], [11.0, 4.4, 9.2], pal.wall); // E solid
    // N wall with 3.6m alley door (`x: +4.6..+8.2`)
    b.wall([2.4, 0.0, 2.4], [4.6, 4.4, 3.2], pal.wall);
    b.wall([8.2, 0.0, 2.4], [10.2, 4.4, 3.2], pal.wall);
    b.trim_wall([4.5, 3.45, 2.4], [8.3, 4.4, 3.2], pal.trim);
    // W wall with 3.6m street door (`z: +4.2..+7.8`)
    b.wall([2.4, 0.0, 2.4], [3.2, 4.4, 4.2], pal.wall);
    b.wall([2.4, 0.0, 7.8], [3.2, 4.4, 9.2], pal.wall);
    b.trim_wall([2.4, 3.45, 4.1], [3.2, 4.4, 7.9], pal.trim);
    b.decor(
        [5.2, 4.28, 5.9],
        [8.0, 4.38, 6.3],
        pal.glow,
        glow_mat,
        false,
    );
    b.light([6.6, 3.7, 6.1], 18.0, pal.light_rgb, 2.8);

    // NE Covered Corner Pavilion (open L-arch framing the northeast alley corner)
    b.deck([2.6, -2.0, -9.8], [10.4, 0.12, -2.6], pal.floor);
    b.deck([2.5, 4.3, -9.9], [10.5, 4.82, -2.5], pal.trim);
    b.wall([2.6, 0.0, -9.8], [10.4, 4.3, -9.0], pal.wall);
    b.wall([9.6, 0.0, -9.0], [10.4, 4.3, -2.6], pal.wall);
    b.trim_wall([2.7, 0.0, -3.5], [3.6, 4.3, -2.6], pal.trim); // corner column

    // SW L-shaped Defensive Street Wall + corner crate cover
    b.wall([-10.4, 0.0, 2.6], [-2.6, 2.6, 3.4], pal.wall);
    b.wall([-10.4, 0.0, 3.4], [-9.6, 2.6, 9.6], pal.wall);
    b.sill([-5.8, 0.0, 5.6], [-3.8, 1.3, 7.6], pal.trim);

    // Street alley NavGraph + corner-room shortcut paths
    let hub = b.nav_pt([0.0, 0.0, 0.0], false);
    let n_st = b.nav_pt([0.0, 0.0, -12.6], false);
    let s_st = b.nav_pt([0.0, 0.0, 12.6], false);
    let w_st = b.nav_pt([-13.2, 0.0, 0.0], false);
    let e_st = b.nav_pt([13.2, 0.0, 0.0], false);
    let nw_rm = b.nav_pt([-6.4, 0.12, -6.0], true);
    let nw_s = b.nav_pt([-6.4, 0.0, -0.8], false);
    let nw_e = b.nav_pt([-0.8, 0.0, -6.0], false);
    let se_rm = b.nav_pt([6.4, 0.12, 6.0], true);
    let se_n = b.nav_pt([6.4, 0.0, 0.8], false);
    let se_w = b.nav_pt([0.8, 0.0, 6.0], false);
    for &st in &[n_st, s_st, w_st, e_st] {
        b.link(hub, st, 0.90);
    }
    b.link(nw_rm, nw_s, 0.92);
    b.link(nw_rm, nw_e, 0.92);
    b.link(nw_s, w_st, 0.92);
    b.link(nw_s, hub, 0.92);
    b.link(nw_e, n_st, 0.92);
    b.link(nw_e, hub, 0.92);
    b.link(se_rm, se_n, 0.92);
    b.link(se_rm, se_w, 0.92);
    b.link(se_n, e_st, 0.92);
    b.link(se_n, hub, 0.92);
    b.link(se_w, s_st, 0.92);
    b.link(se_w, hub, 0.92);

    b.finish();
}

/// Module 4A: Corner Walk-In Bastion Room (`13m x 10m`, ceiling `4.6m`) used to ring CP 2 keeps.
#[inline(never)]
fn spawn_corner_bastion(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &Palette) {
    let mut b = BuildingBuilder::begin(arch, origin, yaw);
    let glow_mat = [0.0, 0.9, 2.5, 3.0];

    b.deck([-6.6, -2.0, -5.2], [6.6, 0.12, 5.2], pal.floor);
    b.deck([-6.8, 4.5, -5.4], [6.8, 5.05, 5.4], pal.trim);

    // Courtyard-facing (-Z) firing embrasure + wide open flank doorways (x = +-6.2)
    b.wall([-6.4, 0.0, -5.0], [-3.2, 4.5, -4.2], pal.wall);
    b.wall([3.2, 0.0, -5.0], [6.4, 4.5, -4.2], pal.wall);
    b.sill([-3.2, 0.0, -4.9], [3.2, 1.18, -4.3], pal.wall);
    b.trim_wall([-6.6, 2.68, -5.1], [6.6, 4.5, -4.2], pal.trim);

    // Rear wall (+Z) with 3.8m breach door
    b.wall([-6.4, 0.0, 4.2], [-1.9, 4.5, 5.0], pal.wall);
    b.wall([1.9, 0.0, 4.2], [6.4, 4.5, 5.0], pal.wall);
    b.trim_wall([-2.0, 3.5, 4.2], [2.0, 4.5, 5.0], pal.trim);

    // Side walls with 3.6m doorways
    for &sx in &[-1.0f32, 1.0] {
        let (x0, x1) = if sx < 0.0 { (-6.4, -5.6) } else { (5.6, 6.4) };
        b.wall([x0, 0.0, -4.2], [x1, 4.5, -1.8], pal.wall);
        b.wall([x0, 0.0, 1.8], [x1, 4.5, 4.2], pal.wall);
        b.trim_wall([x0, 3.5, -1.9], [x1, 4.5, 1.9], pal.trim);
    }

    b.decor(
        [-2.8, 4.38, -0.4],
        [2.8, 4.48, 0.0],
        pal.glow,
        glow_mat,
        false,
    );
    b.light([0.0, 3.7, 0.0], 20.0, pal.light_rgb, 3.0);

    let inside = b.nav_pt([0.0, 0.12, 0.0], true);
    let rear = b.nav_pt([0.0, 0.0, 7.6], false);
    let left = b.nav_pt([-8.8, 0.0, 0.0], false);
    let right = b.nav_pt([8.8, 0.0, 0.0], false);
    b.link(inside, rear, 0.90);
    b.link(inside, left, 0.90);
    b.link(inside, right, 0.90);

    b.finish();
}

/// Module 4B: High-Clearance Monumental Breach Gate (`22m` wide clear span, `6.4m` tall underpass)
/// framing primary hover-tank & infantry approaches into CP 2 without blocking tanks.
#[inline(never)]
fn spawn_breach_gate(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &Palette) {
    let mut b = BuildingBuilder::begin(arch, origin, yaw);
    let glow_mat = [0.0, 0.9, 2.5, 3.0];

    // Twin armored gatehouse pylons leaving 22.0m clear center span for hover tanks
    b.trim_wall([-13.6, -1.8, -2.4], [-11.0, 7.6, 2.4], pal.trim);
    b.trim_wall([11.0, -1.8, -2.4], [13.6, 7.6, 2.4], pal.trim);
    // High overhead bridge beam (`y = 6.4..7.8m`, strictly >= 6.4m vehicle clearance)
    b.deck([-13.8, 6.4, -2.6], [13.8, 7.8, 2.6], pal.wall);
    b.decor(
        [-10.4, 6.26, -0.25],
        [10.4, 6.38, 0.25],
        pal.glow,
        glow_mat,
        false,
    );

    b.finish();
}

/// Module 4C: Caldera Reactor Vault Canopy (4 tall perimeter columns + split overhead canopy at
/// `y = 6.6m` sheltering CP 2 while keeping `r < 20m` open and tank-accessible).
#[inline(never)]
fn spawn_reactor_canopy(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &Palette) {
    let mut b = BuildingBuilder::begin(arch, origin, yaw);
    let glow_mat = [0.0, 0.9, 2.5, 3.0];

    for &(px, pz) in &[
        (-22.0f32, -22.0f32),
        (22.0, -22.0),
        (-22.0, 22.0),
        (22.0, 22.0),
    ] {
        b.trim_wall(
            [px - 2.0, -1.8, pz - 2.0],
            [px + 2.0, 7.6, pz + 2.0],
            pal.trim,
        );
    }
    // Split high canopy wings leaving central skybeam open over the CP plinth!
    b.deck([-24.5, 6.6, -24.5], [-9.5, 7.4, 24.5], pal.trim);
    b.deck([9.5, 6.6, -24.5], [24.5, 7.4, 24.5], pal.trim);
    b.deck([-9.5, 6.6, -24.5], [9.5, 7.4, -14.5], pal.wall);
    b.deck([-9.5, 6.6, 14.5], [9.5, 7.4, 24.5], pal.wall);
    b.decor(
        [-16.5, 6.46, -16.0],
        [-15.8, 6.58, 16.0],
        pal.glow,
        glow_mat,
        false,
    );
    b.decor(
        [15.8, 6.46, -16.0],
        [16.5, 6.58, 16.0],
        pal.glow,
        glow_mat,
        false,
    );
    b.light([-15.0, 5.4, 0.0], 26.0, pal.light_rgb, 3.2);
    b.light([15.0, 5.4, 0.0], 26.0, pal.light_rgb, 3.2);

    b.finish();
}

/// Module 5: Compact Urban Courtyard House (`12m x 10m`, ceiling `4.2m`) with opposing 3.6m
/// street doors, firing embrasure window, interior corner-break cover, and rooftop parapet perch.
#[inline(never)]
fn spawn_courtyard_house(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &Palette) {
    let mut b = BuildingBuilder::begin(arch, origin, yaw);
    let glow_mat = [0.0, 0.9, 2.5, 3.0];

    b.deck([-6.0, -2.8, -5.0], [6.0, 0.12, 5.0], pal.floor);
    b.deck([-6.2, 4.2, -5.2], [6.2, 4.72, 5.2], pal.trim);

    // North (-Z) & South (+Z) walls with wide 3.6m walk-through doorways (`x in -1.8..+1.8`)
    for &sz in &[-1.0f32, 1.0] {
        let (z0, z1) = if sz < 0.0 { (-4.9, -4.2) } else { (4.2, 4.9) };
        b.wall([-5.9, 0.0, z0], [-1.8, 4.2, z1], pal.wall);
        b.wall([1.8, 0.0, z0], [5.9, 4.2, z1], pal.wall);
        b.trim_wall([-1.9, 3.35, z0], [1.9, 4.2, z1], pal.trim);
    }

    // West solid wall (-X) & East firing embrasure wall (+X)
    b.wall([-5.9, 0.0, -4.2], [-5.2, 4.2, 4.2], pal.wall);
    b.wall([5.2, 0.0, -4.2], [5.9, 4.2, -2.0], pal.wall);
    b.wall([5.2, 0.0, 2.0], [5.9, 4.2, 4.2], pal.wall);
    b.sill([5.25, 0.0, -2.0], [5.85, 1.18, 2.0], pal.wall);
    b.trim_wall([5.2, 2.65, -2.1], [5.9, 4.2, 2.1], pal.trim);

    // Interior CQC corner-break bulkhead
    b.trim_wall([-1.6, 0.0, -0.4], [1.2, 4.2, 0.4], pal.trim);

    // Rooftop jetpack perch parapet trim + ceiling light strip
    b.decor(
        [-6.0, 4.72, -5.0],
        [6.0, 5.32, -4.45],
        pal.wall,
        [0.32, 0.56, 0.0, 2.0],
        true,
    );
    b.decor(
        [-6.0, 4.72, 4.45],
        [6.0, 5.32, 5.0],
        pal.wall,
        [0.32, 0.56, 0.0, 2.0],
        true,
    );
    b.decor(
        [-2.2, 4.08, -2.2],
        [2.2, 4.18, -1.85],
        pal.glow,
        glow_mat,
        false,
    );
    b.light([0.0, 3.55, -1.4], 16.0, pal.light_rgb, 2.5);

    let inside = b.nav_pt([2.6, 0.12, 0.0], true);
    let n_out = b.nav_pt([0.0, 0.0, -7.4], false);
    let s_out = b.nav_pt([0.0, 0.0, 7.4], false);
    b.link(n_out, inside, 0.90);
    b.link(inside, s_out, 0.90);

    b.finish();
}

/// Module 6: Urban Covered Arcade (`18m x 7.2m`, ceiling `4.4m`) — colonnaded street gallery
/// with wide open street bays, rear breach exit, rooftop perch deck, and central peek pillar.
#[inline(never)]
fn spawn_urban_arcade(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &Palette) {
    let mut b = BuildingBuilder::begin(arch, origin, yaw);
    let glow_mat = [0.0, 0.9, 2.5, 3.0];

    b.deck([-3.6, -2.8, -9.0], [3.6, 0.12, 9.0], pal.floor);
    b.deck([-3.8, 4.4, -9.2], [3.8, 4.95, 9.2], pal.trim);

    // Rear solid wall (-X) with central 3.8m breach doorway (`z in -1.9..+1.9`)
    b.wall([-3.6, 0.0, -8.8], [-2.9, 4.4, -1.9], pal.wall);
    b.wall([-3.6, 0.0, 1.9], [-2.9, 4.4, 8.8], pal.wall);
    b.trim_wall([-3.6, 3.45, -2.0], [-2.9, 4.4, 2.0], pal.trim);

    // Street-facing (+X) open colonnade piers + upper fascia beam
    for &pz in &[-8.2f32, -3.0, 3.0, 8.2] {
        b.trim_wall([2.7, 0.0, pz - 0.55], [3.6, 4.4, pz + 0.55], pal.trim);
    }
    b.trim_wall([2.7, 3.45, -8.8], [3.6, 4.4, 8.8], pal.wall);

    // Central interior corner-peek pillar
    b.trim_wall([-0.55, 0.0, -0.55], [0.55, 4.4, 0.55], pal.trim);

    // Rooftop jetpack perch parapet blocks + glowing arcade strip
    b.decor(
        [-3.6, 4.95, -8.6],
        [-2.8, 5.55, 8.6],
        pal.wall,
        [0.32, 0.56, 0.0, 2.0],
        true,
    );
    b.decor(
        [-0.2, 4.28, -6.2],
        [0.2, 4.38, -2.2],
        pal.glow,
        glow_mat,
        false,
    );
    b.decor(
        [-0.2, 4.28, 2.2],
        [0.2, 4.38, 6.2],
        pal.glow,
        glow_mat,
        false,
    );
    b.light([0.0, 3.7, 0.0], 20.0, pal.light_rgb, 2.8);

    let s_end = b.nav_pt([0.0, 0.0, -11.4], false);
    let mid = b.nav_pt([1.5, 0.12, 0.0], true);
    let n_end = b.nav_pt([0.0, 0.0, 11.4], false);
    let w_out = b.nav_pt([-5.8, 0.0, 0.0], false);
    b.link(s_end, mid, 0.88);
    b.link(mid, n_end, 0.88);
    b.link(mid, w_out, 0.90);

    b.finish();
}

/// Module 7: Multi-Room Gatehouse Compound (`16m x 12m`, ceiling `4.5m`) — twin interconnected
/// CQC chambers joined by a 3.6m interior doorway, 3 exterior doors, and firing embrasure.
#[inline(never)]
fn spawn_gatehouse_compound(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &Palette) {
    let mut b = BuildingBuilder::begin(arch, origin, yaw);
    let glow_mat = [0.0, 0.9, 2.5, 3.0];

    b.deck([-8.0, -2.8, -6.0], [8.0, 0.12, 6.0], pal.floor);
    b.deck([-8.2, 4.5, -6.2], [8.2, 5.05, 6.2], pal.trim);

    // North wall (-Z): West firing embrasure (`x: -5.4..-2.0`), East 3.8m doorway (`x: 2.0..5.8`)
    b.wall([-7.9, 0.0, -5.9], [-5.4, 4.5, -5.2], pal.wall);
    b.sill([-5.4, 0.0, -5.85], [-2.0, 1.18, -5.25], pal.wall);
    b.trim_wall([-5.5, 2.68, -5.9], [-1.9, 4.5, -5.2], pal.trim);
    b.wall([-2.0, 0.0, -5.9], [2.0, 4.5, -5.2], pal.wall);
    b.trim_wall([1.9, 3.45, -5.9], [5.9, 4.5, -5.2], pal.trim);
    b.wall([5.8, 0.0, -5.9], [7.9, 4.5, -5.2], pal.wall);

    // South wall (+Z): West 3.8m doorway (`x: -5.8..-2.0`), East solid wall
    b.wall([-7.9, 0.0, 5.2], [-5.8, 4.5, 5.9], pal.wall);
    b.trim_wall([-5.9, 3.45, 5.2], [-1.9, 4.5, 5.9], pal.trim);
    b.wall([-2.0, 0.0, 5.2], [7.9, 4.5, 5.9], pal.wall);

    // West solid wall (-X) & East wall (+X) with 3.6m side doorway (`z: -1.8..+1.8`)
    b.wall([-7.9, 0.0, -5.2], [-7.2, 4.5, 5.2], pal.wall);
    b.wall([7.2, 0.0, -5.2], [7.9, 4.5, -1.8], pal.wall);
    b.wall([7.2, 0.0, 1.8], [7.9, 4.5, 5.2], pal.wall);
    b.trim_wall([7.2, 3.45, -1.9], [7.9, 4.5, 1.9], pal.trim);

    // Interior dividing bulkhead with 3.6m connecting doorway (`z: -1.8..+1.8`)
    b.trim_wall([-0.38, 0.0, -5.2], [0.38, 4.5, -1.8], pal.trim);
    b.trim_wall([-0.38, 0.0, 1.8], [0.38, 4.5, 5.2], pal.trim);
    b.trim_wall([-0.38, 3.45, -1.9], [0.38, 4.5, 1.9], pal.trim);

    // Rooftop watch parapet + interior ceiling strips
    b.decor(
        [-8.0, 5.05, -6.0],
        [8.0, 5.65, -5.4],
        pal.wall,
        [0.32, 0.56, 0.0, 2.0],
        true,
    );
    b.decor(
        [-5.4, 4.38, -0.2],
        [-2.2, 4.48, 0.2],
        pal.glow,
        glow_mat,
        false,
    );
    b.decor(
        [2.2, 4.38, -0.2],
        [5.4, 4.48, 0.2],
        pal.glow,
        glow_mat,
        false,
    );
    b.light([0.0, 3.8, 0.0], 22.0, pal.light_rgb, 3.0);

    let w_rm = b.nav_pt([-3.9, 0.12, 0.0], true);
    let e_rm = b.nav_pt([3.9, 0.12, 0.0], true);
    let s_out = b.nav_pt([-3.9, 0.0, 8.6], false);
    let n_out = b.nav_pt([3.9, 0.0, -8.6], false);
    b.link(s_out, w_rm, 0.90);
    b.link(w_rm, e_rm, 0.88);
    b.link(e_rm, n_out, 0.90);

    b.finish();
}

/// Module 8: Paired Urban City-Block Cluster (`16m x 14m`, ceiling `4.4m`) — twin facing
/// walk-in street buildings framing a 4.4m central alley spanned by an overhead sky-lintel bridge.
#[inline(never)]
fn spawn_urban_block_cluster(arch: &mut ArchitectureWorld, origin: Vec3, yaw: f32, pal: &Palette) {
    let mut b = BuildingBuilder::begin(arch, origin, yaw);
    let glow_mat = [0.0, 0.9, 2.5, 3.0];

    for &sx in &[-1.0f32, 1.0] {
        let (x_out, x_in) = if sx < 0.0 { (-8.0, -2.2) } else { (2.2, 8.0) };
        let (xo0, xo1) = if sx < 0.0 { (-8.0, -7.3) } else { (7.3, 8.0) };
        let (xi0, xi1) = if sx < 0.0 { (-2.9, -2.2) } else { (2.2, 2.9) };

        b.deck([x_out, -2.8, -7.0], [x_in, 0.12, 7.0], pal.floor);
        b.deck([x_out - 0.1, 4.4, -7.1], [x_in + 0.1, 4.92, 7.1], pal.trim);

        // N/S solid end walls
        b.wall([x_out, 0.0, -7.0], [x_in, 4.4, -6.3], pal.wall);
        b.wall([x_out, 0.0, 6.3], [x_in, 4.4, 7.0], pal.wall);

        // Outer & alley-facing walls each with aligned 3.8m cut-through doorway (`z: -1.9..+1.9`)
        for &(wx0, wx1) in &[(xo0, xo1), (xi0, xi1)] {
            b.wall([wx0, 0.0, -6.3], [wx1, 4.4, -1.9], pal.wall);
            b.wall([wx0, 0.0, 1.9], [wx1, 4.4, 6.3], pal.wall);
            b.trim_wall([wx0, 3.45, -2.0], [wx1, 4.4, 2.0], pal.trim);
        }
    }

    // Shadowed overhead sky-lintel bridge spanning the 4.4m pedestrian alley (`y: 4.4..5.1m`)
    b.deck([-2.2, 4.4, -2.4], [2.2, 5.1, 2.4], pal.wall);
    b.decor(
        [-1.8, 4.26, -0.25],
        [1.8, 4.38, 0.25],
        pal.glow,
        glow_mat,
        false,
    );
    b.light([0.0, 3.85, 0.0], 20.0, pal.light_rgb, 2.8);

    let alley_n = b.nav_pt([0.0, 0.0, -9.4], false);
    let alley_mid = b.nav_pt([0.0, 0.0, 0.0], false);
    let alley_s = b.nav_pt([0.0, 0.0, 9.4], false);
    let e_out = b.nav_pt([10.4, 0.0, 0.0], false);
    b.link(alley_n, alley_mid, 0.88);
    b.link(alley_mid, alley_s, 0.88);
    b.link(alley_mid, e_out, 0.92);

    b.finish();
}

/// Spawns one of the 4 compact urban CQC modules based on `variant % 4` when `site_valid_extra` passes.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn try_spawn_urban_module(
    map: &MapSpec,
    arch: &mut ArchitectureWorld,
    x: f32,
    z: f32,
    yaw: f32,
    variant: usize,
    pal: &Palette,
    max_buildings: usize,
) -> bool {
    let (hx, hz) = match variant % 4 {
        0 => (6.2, 5.2),
        1 => (3.8, 9.2),
        2 => (8.2, 6.2),
        _ => (8.2, 7.2),
    };
    let Some(y) = site_valid_extra(map, arch, x, z, yaw, hx, hz, max_buildings) else {
        return false;
    };
    let origin = Vec3::new(x, y, z);
    match variant % 4 {
        0 => spawn_courtyard_house(arch, origin, yaw, pal),
        1 => spawn_urban_arcade(arch, origin, yaw, pal),
        2 => spawn_gatehouse_compound(arch, origin, yaw, pal),
        _ => spawn_urban_block_cluster(arch, origin, yaw, pal),
    }
    true
}

/// Builds all seeded single-level indoor compounds, covered passageways, urban alleys,
/// and the precomputed `NavGraph` routing table for `map`, scaled by `map.building_density`.
#[inline(never)]
pub fn build_architecture(map: &MapSpec, _rng: &mut Rng) -> ArchitectureWorld {
    if map.archetype == MapArchetype::IndoorBase {
        return super::floorplan::build_indoor_base(map);
    }
    let mut arch = ArchitectureWorld::default();
    let density = map.building_density;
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

    let rot_uv = |cx: f32, cz: f32, u: f32, v: f32, yaw: f32| -> (f32, f32) {
        let (s, c) = yaw.sin_cos();
        (cx + u * c + v * s, cz - u * s + v * c)
    };

    // Register all active Command Post nodes (0..cp_count) and corridor road stops FIRST;
    // explicit unobstructed corridor edges are verified right before global NavGraph stitching.
    for cp in map.cps() {
        let y = map.terrain_height(cp.x, cp.z);
        arch.nav
            .push_node(Vec3::new(cp.x, y, cp.z), Some(cp.id as u8), false);
    }
    let mut corr_chains: [([u8; 5], usize); crate::terrain_math::MAX_CORRIDORS] =
        [([0; 5], 0); crate::terrain_math::MAX_CORRIDORS];
    for (ci, c) in map.corridors().iter().enumerate() {
        let len = (c.b - c.a).length();
        let stops: &[f32] = if ci < 2 || len > 250.0 {
            &[0.25, 0.50, 0.75]
        } else {
            &[0.33, 0.67]
        };
        let mut chain = [0u8; 5];
        chain[0] = c.cp_a;
        let mut clen = 1usize;
        for &t in stops {
            let pt = c.a.lerp(c.b, t);
            let y = map.terrain_height(pt.x, pt.y);
            if let Some(nid) = arch.nav.push_node(Vec3::new(pt.x, y, pt.y), None, false) {
                chain[clen] = nid;
                clen += 1;
            }
        }
        chain[clen] = c.cp_b;
        clen += 1;
        corr_chains[ci] = (chain, clen);
    }

    // -------------------------------------------------------------------------
    // 1. CP 2 Central Stronghold Centerpiece (Archetype-specific, clear of r < 23m capture plaza)
    // -------------------------------------------------------------------------
    let cp2_origin = Vec3::new(cp2.x, cp2.target_height, cp2.z);
    let face_cp2 = |bx: f32, bz: f32| -> f32 { (bx - cp2.x).atan2(bz - cp2.z) };
    let clear_other_cps = |bx: f32, bz: f32| -> bool {
        map.cps()
            .iter()
            .all(|c| c.id == center_id || ((bx - c.x).powi(2) + (bz - c.z).powi(2)).sqrt() >= 30.0)
    };
    if density == BuildingDensity::Sparse {
        // Sparse: open combined-arms battlefield — lightweight focal centerpiece + 1 home bunker/side
        match map.archetype {
            MapArchetype::CalderaBasin => {
                spawn_reactor_canopy(&mut arch, cp2_origin, axis_yaw, &pal_neutral);
                for &(u, v) in &[(-31.0f32, 0.0f32), (31.0, 0.0)] {
                    let (bx, bz) = rot_uv(cp2.x, cp2.z, u, v, axis_yaw);
                    if clear_other_cps(bx, bz) {
                        let by = map.terrain_height(bx, bz);
                        spawn_corner_bastion(
                            &mut arch,
                            Vec3::new(bx, by, bz),
                            face_cp2(bx, bz),
                            &pal_neutral,
                        );
                    }
                }
            }
            _ => {
                for &(u, v) in &[(-27.0f32, -25.0f32), (27.0, 25.0)] {
                    let (bx, bz) = rot_uv(cp2.x, cp2.z, u, v, axis_yaw);
                    if clear_other_cps(bx, bz) {
                        let by = map.terrain_height(bx, bz);
                        spawn_corner_bastion(
                            &mut arch,
                            Vec3::new(bx, by, bz),
                            face_cp2(bx, bz),
                            &pal_neutral,
                        );
                    }
                }
            }
        }
        // Single walk-in bunker per home base for open vehicle-centric matches
        for (cp, pal) in [(cp0, &pal_van), (cp4, &pal_dom)] {
            let to_c = Vec2::new(cp2.x - cp.x, cp2.z - cp.z).normalize_or_zero();
            let fwd_yaw = (-to_c.x).atan2(-to_c.y);
            let frame_yaw = fwd_yaw + PI;
            for &(u, v, dy) in &[(-29.0f32, 26.0f32, -0.25f32), (29.0, 26.0, 0.25)] {
                let (bx, bz) = rot_uv(cp.x, cp.z, u, v, frame_yaw);
                if let Some(by) = site_valid(map, &arch, bx, bz, fwd_yaw + dy, 9.2, 7.2, false) {
                    spawn_walk_in_bunker(&mut arch, Vec3::new(bx, by, bz), fwd_yaw + dy, pal);
                    break;
                }
            }
        }
    } else {
        match map.archetype {
            MapArchetype::CalderaBasin => {
                spawn_reactor_canopy(&mut arch, cp2_origin, axis_yaw, &pal_neutral);
                // 4 radial walk-in breach bastions framing perimeter approaches, facing inward to CP 2
                for &(u, v) in &[
                    (-31.0f32, 0.0f32),
                    (31.0, 0.0),
                    (-24.0, -29.0),
                    (24.0, 29.0),
                ] {
                    let (bx, bz) = rot_uv(cp2.x, cp2.z, u, v, axis_yaw);
                    if clear_other_cps(bx, bz) {
                        let by = map.terrain_height(bx, bz);
                        spawn_corner_bastion(
                            &mut arch,
                            Vec3::new(bx, by, bz),
                            face_cp2(bx, bz),
                            &pal_neutral,
                        );
                    }
                }
            }
            MapArchetype::Archipelago | MapArchetype::TwinRidges => {
                // Urban Courtyard: 4 corner walk-in garrison rooms + twin flanking covered galleries
                for &(u, v) in &[
                    (-26.0f32, -24.0f32),
                    (26.0, -24.0),
                    (-26.0, 24.0),
                    (26.0, 24.0),
                ] {
                    let (bx, bz) = rot_uv(cp2.x, cp2.z, u, v, axis_yaw);
                    if clear_other_cps(bx, bz) {
                        let by = map.terrain_height(bx, bz);
                        spawn_corner_bastion(
                            &mut arch,
                            Vec3::new(bx, by, bz),
                            face_cp2(bx, bz),
                            &pal_neutral,
                        );
                    }
                }
                for &side in &[-1.0f32, 1.0] {
                    let (px, pz) = rot_uv(cp2.x, cp2.z, side * 35.0, 0.0, axis_yaw);
                    if let Some(py) = site_valid(map, &arch, px, pz, axis_yaw, 4.4, 15.2, false) {
                        spawn_covered_passage(
                            &mut arch,
                            Vec3::new(px, py, pz),
                            axis_yaw + if side > 0.0 { PI } else { 0.0 },
                            &pal_neutral,
                        );
                    }
                }
            }
            MapArchetype::CanyonCitadel | MapArchetype::MountainPass | MapArchetype::IndoorBase => {
                // Enclosed Courtyard Keep: 4 corner walk-in bastions + E/W covered cloisters + N/S breach gates
                for &(u, v) in &[
                    (-27.0f32, -25.0f32),
                    (27.0, -25.0),
                    (-27.0, 25.0),
                    (27.0, 25.0),
                ] {
                    let (bx, bz) = rot_uv(cp2.x, cp2.z, u, v, axis_yaw);
                    if clear_other_cps(bx, bz) {
                        let by = map.terrain_height(bx, bz);
                        spawn_corner_bastion(
                            &mut arch,
                            Vec3::new(bx, by, bz),
                            face_cp2(bx, bz),
                            &pal_neutral,
                        );
                    }
                }
                for &side in &[-1.0f32, 1.0] {
                    let (px, pz) = rot_uv(cp2.x, cp2.z, side * 36.0, 0.0, axis_yaw);
                    if let Some(py) = site_valid(map, &arch, px, pz, axis_yaw, 4.4, 15.2, false) {
                        spawn_covered_passage(
                            &mut arch,
                            Vec3::new(px, py, pz),
                            axis_yaw + if side > 0.0 { PI } else { 0.0 },
                            &pal_neutral,
                        );
                    }
                    let (gx, gz) = rot_uv(cp2.x, cp2.z, 0.0, side * 33.0, axis_yaw);
                    if clear_other_cps(gx, gz) {
                        let gy = map.terrain_height(gx, gz);
                        spawn_breach_gate(&mut arch, Vec3::new(gx, gy, gz), axis_yaw, &pal_neutral);
                    }
                }
            }
        }

        // ---------------------------------------------------------------------
        // 2. Home Bases (CP 0 & CP 4): Twin Walk-In Command Bunkers facing the frontline
        // ---------------------------------------------------------------------
        for (cp, pal) in [(cp0, &pal_van), (cp4, &pal_dom)] {
            let to_c = Vec2::new(cp2.x - cp.x, cp2.z - cp.z).normalize_or_zero();
            let fwd_yaw = (-to_c.x).atan2(-to_c.y);
            let frame_yaw = fwd_yaw + PI;
            for &(u, v, dy) in &[(-29.0f32, 26.0f32, -0.25f32), (29.0, 26.0, 0.25)] {
                let (bx, bz) = rot_uv(cp.x, cp.z, u, v, frame_yaw);
                if let Some(by) = site_valid(map, &arch, bx, bz, fwd_yaw + dy, 9.2, 7.2, false) {
                    spawn_walk_in_bunker(&mut arch, Vec3::new(bx, by, bz), fwd_yaw + dy, pal);
                }
            }
        }

        // ---------------------------------------------------------------------
        // 3. Flank Outposts: Walk-In Command Bunkers overlooking center focus
        // ---------------------------------------------------------------------
        let mut flank_bunkers = 0usize;
        for cp in map.cps() {
            if cp.id == van_id || cp.id == dom_id || cp.id == center_id || flank_bunkers >= 4 {
                continue;
            }
            let pal = match cp.initial_faction {
                Faction::Vanguard => &pal_van,
                Faction::Dominion => &pal_dom,
                Faction::Neutral => &pal_neutral,
            };
            let to_c = Vec2::new(cp2.x - cp.x, cp2.z - cp.z).normalize_or_zero();
            let fwd_yaw = (-to_c.x).atan2(-to_c.y);
            let frame_yaw = (-to_c.y).atan2(to_c.x);
            for &(u, v, dy) in &[(25.0f32, -16.0f32, -0.32f32), (25.0, 16.0, 0.32)] {
                let (bx, bz) = rot_uv(cp.x, cp.z, u, v, frame_yaw);
                if let Some(by) = site_valid(map, &arch, bx, bz, fwd_yaw + dy, 9.2, 7.2, false) {
                    spawn_walk_in_bunker(&mut arch, Vec3::new(bx, by, bz), fwd_yaw + dy, pal);
                    flank_bunkers += 1;
                    break;
                }
            }
        }

        // ---------------------------------------------------------------------
        // 4. Mid-Corridor CQC Zones (Covered Passageways + Urban Alley Compounds + Walk-In Bunkers)
        //    Strictly outside the >= 22m central hover-tank thoroughfare!
        // ---------------------------------------------------------------------
        let main_n = map.corridor_count.min(2);
        for c_idx in 0..main_n {
            let c = map.corridors[c_idx];
            let dir = (c.b - c.a).normalize_or_zero();
            let perp = Vec2::new(-dir.y, dir.x);
            let dir_yaw = (-dir.x).atan2(-dir.y);
            let pal = if c_idx == 0 { &pal_van } else { &pal_dom };
            let sign = if c_idx == 0 { 1.0f32 } else { -1.0 };

            let pass_yaw = if sign > 0.0 { dir_yaw + PI } else { dir_yaw };
            let mut placed_pass = false;
            for &t in &[0.50f32, 0.38, 0.62, 0.30, 0.70] {
                let p_mid = c.a.lerp(c.b, t) + perp * (sign * 20.5);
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
            if !placed_pass {
                for &t in &[0.46f32, 0.54, 0.38] {
                    let bp = c.a.lerp(c.b, t) + perp * (sign * 23.0);
                    if let Some(by) = site_valid(map, &arch, bp.x, bp.y, dir_yaw, 9.2, 7.2, true) {
                        spawn_walk_in_bunker(&mut arch, Vec3::new(bp.x, by, bp.y), dir_yaw, pal);
                        break;
                    }
                }
            }

            let mut placed_alley = false;
            for &t in &[0.50f32, 0.62, 0.38, 0.70, 0.30] {
                let a_mid = c.a.lerp(c.b, t) - perp * (sign * 24.5);
                if let Some(ay) =
                    site_valid(map, &arch, a_mid.x, a_mid.y, dir_yaw, 11.2, 10.2, true)
                {
                    spawn_alley_compound(&mut arch, Vec3::new(a_mid.x, ay, a_mid.y), dir_yaw, pal);
                    placed_alley = true;
                    break;
                }
            }
            if !placed_alley {
                for &t in &[0.44f32, 0.56, 0.36] {
                    let bp = c.a.lerp(c.b, t) - perp * (sign * 23.5);
                    if let Some(by) =
                        site_valid(map, &arch, bp.x, bp.y, dir_yaw + PI, 9.2, 7.2, true)
                    {
                        spawn_walk_in_bunker(
                            &mut arch,
                            Vec3::new(bp.x, by, bp.y),
                            dir_yaw + PI,
                            pal,
                        );
                        break;
                    }
                }
            }
        }

        // Flank corridors (2..corridor_count): Walk-In Command Bunker on mid-lane flank shoulder
        let flank_end = map.corridor_count.min(6);
        for c_idx in main_n..flank_end {
            let c = map.corridors[c_idx];
            let dir = (c.b - c.a).normalize_or_zero();
            let perp = Vec2::new(-dir.y, dir.x);
            let dir_yaw = (-dir.x).atan2(-dir.y);
            let pal = if c_idx < 4 { &pal_van } else { &pal_dom };
            let bp = c.a.lerp(c.b, 0.50) + perp * (if c_idx % 2 == 0 { 22.0 } else { -22.0 });
            if let Some(by) = site_valid(map, &arch, bp.x, bp.y, dir_yaw, 9.2, 7.2, true) {
                spawn_walk_in_bunker(&mut arch, Vec3::new(bp.x, by, bp.y), dir_yaw, pal);
            }
        }
    }

    // -------------------------------------------------------------------------
    // 4b. Dense & Urban Tier Expansions (2x-2.5x Dense, 3x-4x Urban CQC District)
    // -------------------------------------------------------------------------
    if matches!(density, BuildingDensity::Dense | BuildingDensity::Urban) {
        let cap = if density == BuildingDensity::Urban {
            MAX_URBAN_BUILDINGS
        } else {
            MAX_DENSE_BUILDINGS
        };
        let seed_mix = (map.seed as usize).wrapping_mul(17);
        let main_n = map.corridor_count.min(2);
        let flank_end = map.corridor_count.min(6);

        // Pass A (Dense + Urban): Secondary CQC flanks weaving along main corridors (0..main_n)
        for c_idx in 0..main_n {
            let c = map.corridors[c_idx];
            let dir = (c.b - c.a).normalize_or_zero();
            let perp = Vec2::new(-dir.y, dir.x);
            let dir_yaw = (-dir.x).atan2(-dir.y);
            let pal = if c_idx == 0 { &pal_van } else { &pal_dom };
            for (si, &t) in [0.22f32, 0.36, 0.64, 0.78].iter().enumerate() {
                for &side in &[-1.0f32, 1.0] {
                    let variant = (seed_mix + c_idx * 3 + si + usize::from(side > 0.0)) % 4;
                    let yaw = if side > 0.0 { dir_yaw + PI } else { dir_yaw };
                    for &lat in &[22.5f32, 26.5, 31.0] {
                        let pt = c.a.lerp(c.b, t) + perp * (side * lat);
                        if try_spawn_urban_module(
                            map, &mut arch, pt.x, pt.y, yaw, variant, pal, cap,
                        ) {
                            break;
                        }
                    }
                }
            }
        }

        // Pass B (Dense + Urban): Flank corridor street-fighting clusters
        for c_idx in main_n..flank_end {
            let c = map.corridors[c_idx];
            let dir = (c.b - c.a).normalize_or_zero();
            let perp = Vec2::new(-dir.y, dir.x);
            let dir_yaw = (-dir.x).atan2(-dir.y);
            let pal = if c_idx < 4 { &pal_van } else { &pal_dom };
            for (si, &t) in [0.26f32, 0.44, 0.62, 0.78].iter().enumerate() {
                for &side in &[-1.0f32, 1.0] {
                    let variant = (seed_mix + c_idx * 5 + si + usize::from(side > 0.0)) % 4;
                    let yaw = if side > 0.0 { dir_yaw + PI } else { dir_yaw };
                    for &lat in &[20.0f32, 25.0] {
                        let pt = c.a.lerp(c.b, t) + perp * (side * lat);
                        if try_spawn_urban_module(
                            map, &mut arch, pt.x, pt.y, yaw, variant, pal, cap,
                        ) {
                            break;
                        }
                    }
                }
            }
        }

        // Pass C (Dense + Urban): Outer CP perimeter CQC garrisons & center approach anchors
        for &(u, v, var) in &[
            (-44.0f32, -38.0f32, 2usize),
            (44.0, -38.0, 0),
            (-44.0, 38.0, 0),
            (44.0, 38.0, 2),
        ] {
            let (bx, bz) = rot_uv(cp2.x, cp2.z, u, v, axis_yaw);
            try_spawn_urban_module(
                map,
                &mut arch,
                bx,
                bz,
                face_cp2(bx, bz),
                var,
                &pal_neutral,
                cap,
            );
        }
        for cp in map.cps() {
            if cp.id == center_id {
                continue;
            }
            let pal = match cp.initial_faction {
                Faction::Vanguard => &pal_van,
                Faction::Dominion => &pal_dom,
                Faction::Neutral => &pal_neutral,
            };
            let to_c = Vec2::new(cp2.x - cp.x, cp2.z - cp.z).normalize_or_zero();
            let fwd_yaw = (-to_c.x).atan2(-to_c.y);
            for (k, &(u, v)) in [
                (-38.0f32, -24.0f32),
                (38.0, -24.0),
                (-36.0, 28.0),
                (36.0, 28.0),
            ]
            .iter()
            .enumerate()
            {
                let (bx, bz) = rot_uv(cp.x, cp.z, u, v, fwd_yaw);
                try_spawn_urban_module(
                    map,
                    &mut arch,
                    bx,
                    bz,
                    fwd_yaw + if k % 2 == 0 { 0.0 } else { PI * 0.5 },
                    (seed_mix + cp.id + k) % 4,
                    pal,
                    cap,
                );
            }
        }
    }

    if density == BuildingDensity::Urban {
        let cap = MAX_URBAN_BUILDINGS;
        let seed_mix = (map.seed as usize).wrapping_mul(31);
        let main_n = map.corridor_count.min(2);
        let flank_end = map.corridor_count.min(6);

        // Pass D (Urban): Second-row parallel city-block back-streets along main corridors
        for c_idx in 0..main_n {
            let c = map.corridors[c_idx];
            let dir = (c.b - c.a).normalize_or_zero();
            let perp = Vec2::new(-dir.y, dir.x);
            let dir_yaw = (-dir.x).atan2(-dir.y);
            let pal = if c_idx == 0 { &pal_van } else { &pal_dom };
            for (si, &t) in [0.18f32, 0.30, 0.42, 0.54, 0.66, 0.78].iter().enumerate() {
                for &side in &[-1.0f32, 1.0] {
                    let variant = (seed_mix + c_idx * 7 + si * 2 + usize::from(side > 0.0)) % 4;
                    let yaw = if (si + usize::from(side > 0.0)).is_multiple_of(2) {
                        dir_yaw
                    } else {
                        dir_yaw + PI * 0.5
                    };
                    for &lat in &[42.0f32, 48.0, 56.0] {
                        let pt = c.a.lerp(c.b, t) + perp * (side * lat);
                        if try_spawn_urban_module(
                            map, &mut arch, pt.x, pt.y, yaw, variant, pal, cap,
                        ) {
                            break;
                        }
                    }
                }
            }
        }

        // Pass E (Urban): Interconnected 4-quadrant Mos Eisley urban district grid blocks
        for &su in &[-1.0f32, 1.0] {
            for &sv in &[-1.0f32, 1.0] {
                let pal = if sv < 0.0 { &pal_van } else { &pal_dom };
                for (ui, &u_mag) in [48.0f32, 74.0, 100.0].iter().enumerate() {
                    for (vi, &v_mag) in [38.0f32, 64.0, 90.0, 116.0].iter().enumerate() {
                        let (bx, bz) = rot_uv(cp2.x, cp2.z, su * u_mag, sv * v_mag, axis_yaw);
                        let variant = (seed_mix + ui * 3 + vi) % 4;
                        let block_yaw = axis_yaw
                            + if (ui + vi).is_multiple_of(2) {
                                0.0
                            } else {
                                PI * 0.5
                            };
                        try_spawn_urban_module(
                            map, &mut arch, bx, bz, block_yaw, variant, pal, cap,
                        );
                    }
                }
            }
        }

        // Pass F (Urban): Second-row flank-corridor neighborhoods & outer CP urban fringes
        for c_idx in main_n..flank_end {
            let c = map.corridors[c_idx];
            let dir = (c.b - c.a).normalize_or_zero();
            let perp = Vec2::new(-dir.y, dir.x);
            let dir_yaw = (-dir.x).atan2(-dir.y);
            let pal = if c_idx < 4 { &pal_van } else { &pal_dom };
            for (si, &t) in [0.20f32, 0.38, 0.58, 0.76].iter().enumerate() {
                for &side in &[-1.0f32, 1.0] {
                    let pt = c.a.lerp(c.b, t) + perp * (side * 38.0);
                    try_spawn_urban_module(
                        map,
                        &mut arch,
                        pt.x,
                        pt.y,
                        dir_yaw + if si.is_multiple_of(2) { 0.0 } else { PI * 0.5 },
                        (seed_mix + c_idx + si) % 4,
                        pal,
                        cap,
                    );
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
    let max_stitch_dist = match density {
        BuildingDensity::Sparse | BuildingDensity::Normal => 165.0,
        BuildingDensity::Dense => 125.0,
        BuildingDensity::Urban => 115.0,
    };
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
                arch.nav.push_edge(i as u8, j as u8, 1.0);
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

            let min_b = if map.cp_count <= 3 { 6 } else { 8 };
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
                arch.visuals
                    .iter()
                    .all(|v| v.model.cols[0].iter().all(|x| x.is_finite())),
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
                        u8::MAX,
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
    fn building_density_strictly_scales_counts_across_seeds_and_archetypes() {
        let mut sums = [0usize; 4];
        let mut box_sums = [0usize; 4];
        let mut vis_sums = [0usize; 4];
        let seeds: [u64; 10] = [1, 7, 13, 21, 42, 77, 108, 256, 512, 999];

        for &seed in &seeds {
            let mut b_counts = [0usize; 4];
            let mut bx_counts = [0usize; 4];
            for (idx, density) in BuildingDensity::ALL.into_iter().enumerate() {
                let map = MapSpec::generate(
                    seed,
                    MapOverrides {
                        building_density: Some(density),
                        ..MapOverrides::default()
                    },
                );
                let mut rng = Rng::from_seed(seed ^ 0xD3A5_1710);
                let arch = ArchitectureWorld::generate(&map, &mut rng);
                b_counts[idx] = arch.buildings.len();
                bx_counts[idx] = arch.boxes.len();
                sums[idx] += arch.buildings.len();
                box_sums[idx] += arch.boxes.len();
                vis_sums[idx] += arch.visuals.len();
                assert!(
                    arch.visuals.len() <= MAX_ARCH_VISUALS,
                    "seed {seed} {density:?} exceeded visual cap: {}",
                    arch.visuals.len()
                );
            }
            assert!(
                b_counts[0] < b_counts[1] && b_counts[1] < b_counts[2] && b_counts[2] < b_counts[3],
                "seed {seed}: building counts must strictly increase Sparse < Normal < Dense < Urban, got {b_counts:?}"
            );
            assert!(
                bx_counts[0] < bx_counts[1]
                    && bx_counts[1] < bx_counts[2]
                    && bx_counts[2] < bx_counts[3],
                "seed {seed}: box counts must strictly increase Sparse < Normal < Dense < Urban, got {bx_counts:?}"
            );
        }

        let n = seeds.len();
        eprintln!(
            "Avg buildings [Sparse, Normal, Dense, Urban]: [{}, {}, {}, {}] | Avg visuals: [{}, {}, {}, {}]",
            sums[0] / n,
            sums[1] / n,
            sums[2] / n,
            sums[3] / n,
            vis_sums[0] / n,
            vis_sums[1] / n,
            vis_sums[2] / n,
            vis_sums[3] / n
        );
        // Average Dense should be ~2x+ Normal and Urban ~3x+ Normal
        assert!(
            sums[2] >= sums[1] * 2 - sums[1] / 5,
            "Dense average buildings ({}) should be ~2x Normal ({})",
            sums[2] / n,
            sums[1] / n
        );
        assert!(
            sums[3] >= sums[1] * 3 - sums[1] / 4,
            "Urban average buildings ({}) should be ~3x+ Normal ({})",
            sums[3] / n,
            sums[1] / n
        );
    }

    #[test]
    fn dense_and_urban_modes_satisfy_clearances_non_overlap_and_navgraph() {
        for &density in &[BuildingDensity::Dense, BuildingDensity::Urban] {
            for arch_type in MapArchetype::OUTDOOR {
                for &seed in &[7u64, 42, 137] {
                    let map_base = MapSpec::generate(
                        seed,
                        MapOverrides {
                            archetype: Some(arch_type),
                            building_density: Some(BuildingDensity::Normal),
                            ..MapOverrides::default()
                        },
                    );
                    let mut rng0 = Rng::from_seed(seed ^ 0x574F_524C);
                    let base_count = ArchitectureWorld::generate(&map_base, &mut rng0)
                        .buildings
                        .len();

                    let map = MapSpec::generate(
                        seed,
                        MapOverrides {
                            archetype: Some(arch_type),
                            building_density: Some(density),
                            ..MapOverrides::default()
                        },
                    );
                    let mut rng = Rng::from_seed(seed ^ 0x574F_524C);
                    let arch = ArchitectureWorld::generate(&map, &mut rng);

                    assert!(
                        arch.buildings.len() > base_count,
                        "{density:?}/{arch_type:?}/seed={seed} must add buildings above Normal ({base_count})"
                    );
                    assert!(arch.visuals.len() <= MAX_ARCH_VISUALS);
                    assert!(
                        arch.visuals
                            .iter()
                            .all(|v| v.model.cols[0].iter().all(|x| x.is_finite()))
                    );

                    // 1. Starfighter landing pads strictly clear
                    for pad in &map.landing_pads {
                        let p = Vec3::new(pad.x, map.terrain_height(pad.x, pad.z), pad.z);
                        assert!(
                            !arch.overlaps_solid(p, pad.radius * 0.85, 4.5),
                            "{density:?}/{arch_type:?}/seed={seed} building intrudes on landing pad {}",
                            pad.name
                        );
                    }

                    // 2. Inner CP capture cores strictly clear
                    for cp in map.cps() {
                        let p = Vec3::new(cp.x, map.terrain_height(cp.x, cp.z), cp.z);
                        assert!(
                            !arch.overlaps_solid(p, 11.5, 4.0),
                            "{density:?}/{arch_type:?}/seed={seed} building intrudes on CP {}",
                            cp.id
                        );
                    }

                    // 3. Hover-tank patrol lanes unobstructed
                    for lane in &map.tank_lanes {
                        for &wp in lane {
                            let p = Vec3::new(wp.x, map.terrain_height(wp.x, wp.y), wp.y);
                            assert!(
                                !arch.overlaps_solid(p, 3.8, 3.2),
                                "{density:?}/{arch_type:?}/seed={seed} blocks tank lane at {wp:?}"
                            );
                        }
                    }

                    // 4. Every added Dense/Urban building must have zero AABB overlap with any other building
                    for (i, added) in arch.buildings.iter().enumerate().skip(base_count) {
                        let bi = &added.world_aabb;
                        for (j, other) in arch.buildings.iter().enumerate() {
                            if i == j {
                                continue;
                            }
                            let bj = &other.world_aabb;
                            let overlap_xz = bi.max.x > bj.min.x
                                && bi.min.x < bj.max.x
                                && bi.max.z > bj.min.z
                                && bi.min.z < bj.max.z;
                            assert!(
                                !overlap_xz,
                                "{density:?}/{arch_type:?}/seed={seed} added building {i} overlaps building {j}"
                            );
                        }
                    }

                    // 5. NavGraph doorway portals registered & CP 0 -> center -> dom fully connected
                    assert!(
                        arch.nav.nodes.iter().any(|nd| nd.indoor),
                        "{density:?}/{arch_type:?}/seed={seed} must register indoor doorway portals"
                    );
                    let mid = map.center_cp_idx();
                    let dom = map.dominion_home_cp();
                    for &(start_cp, goal_cp) in &[(0usize, mid), (mid, dom), (dom, mid)] {
                        let mut cur = start_cp;
                        let mut reached = false;
                        for _ in 0..48 {
                            let hop = arch.nav.next_hop[cur][goal_cp];
                            assert_ne!(
                                hop,
                                u8::MAX,
                                "{density:?}/{arch_type:?}/seed={seed} disconnected NavGraph {start_cp}->{goal_cp}"
                            );
                            cur = hop as usize;
                            if arch.nav.nodes[cur].cp_id == Some(goal_cp as u8) {
                                reached = true;
                                break;
                            }
                        }
                        assert!(
                            reached,
                            "{density:?}/{arch_type:?}/seed={seed} NavGraph failed {start_cp}->{goal_cp}"
                        );
                    }
                }
            }
        }
    }
}
