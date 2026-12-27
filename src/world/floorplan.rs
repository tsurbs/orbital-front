//! Scratch-built seeded 180°-symmetric Procedural Indoor Base Floorplan Generator (PRD 025).
//!
//! Carves a multi-room, multi-route loop megastructure on a `15 × 19` grid (`180 m × 228 m`)
//! featuring a soaring Central Reactor Atrium (`CP C`), twin Launchable Starfighter Hangar Bays
//! (`CP A` & `CP E`), mirrored Flank Wing Command Rooms (`CP B` & `CP D`), seeded Auxiliary
//! Chambers, zero-dead-end looping corridors, Timed Motorized Blast Doors, interior overlook
//! windows, per-room spatial `BuildingInstance`s, and a direct room-to-room `NavGraph`.

use crate::math::{Aabb, Mat4, Quat, Rng, Vec2, Vec3, clamp};
use crate::terrain_math::{BiomeId, MapSpec};
use crate::types::{Faction, FloorplanRect, MeshId, PointLight, RenderInstance};

use super::architecture::{
    ArchBox, ArchBoxKind, ArchitectureWorld, BlastDoor, BuildingInstance, HangarBaySpec,
    MAX_NAV_NODES,
};

pub const GRID_W: usize = 15;
pub const GRID_H: usize = 19;
pub const GRID_CELLS: usize = GRID_W * GRID_H;
pub const CELL_SIZE: f32 = 12.0;
pub const BASE_FLOOR_Y: f32 = 24.0;

pub const CEIL_CORRIDOR: f32 = 6.8;
pub const CEIL_AUX: f32 = 8.6;
pub const CEIL_WING: f32 = 9.6;
pub const CEIL_ATRIUM: f32 = 13.5;
pub const CEIL_HANGAR: f32 = 15.0;

pub const DOOR_CLEAR_W: f32 = 6.4;
pub const DOOR_CLEAR_H: f32 = 5.2;
pub const HANGAR_MOUTH_HALF_W: f32 = 13.0;
pub const HANGAR_MOUTH_H: f32 = 12.5;
const WALL_HALF_T: f32 = 0.36;

pub const INDOOR_CP_NAMES: [&str; 5] = [
    "VANGUARD HANGAR BAY",
    "WEST WING COMMAND",
    "CENTRAL REACTOR ATRIUM",
    "EAST WING COMMAND",
    "DOMINION HANGAR BAY",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CellKind {
    Void = 0,
    Atrium = 1,
    HangarBay = 2,
    WingCommand = 3,
    AuxRoom = 4,
    Corridor = 5,
}

impl CellKind {
    #[inline]
    pub const fn ceiling_height(self) -> f32 {
        match self {
            Self::Void => 0.0,
            Self::Atrium => CEIL_ATRIUM,
            Self::HangarBay => CEIL_HANGAR,
            Self::WingCommand => CEIL_WING,
            Self::AuxRoom => CEIL_AUX,
            Self::Corridor => CEIL_CORRIDOR,
        }
    }

    #[inline]
    pub const fn is_room(self) -> bool {
        matches!(
            self,
            Self::Atrium | Self::HangarBay | Self::WingCommand | Self::AuxRoom
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EdgeKind {
    Solid = 0,
    Open = 1,
    Archway = 2,
    BlastDoor = 3,
    WindowWall = 4,
}

impl EdgeKind {
    #[inline]
    pub const fn is_passable(self) -> bool {
        matches!(self, Self::Open | Self::Archway | Self::BlastDoor)
    }

    #[inline]
    pub const fn is_door(self) -> bool {
        matches!(self, Self::Archway | Self::BlastDoor)
    }
}

pub const MAX_FLOORPLAN_ROOMS: usize = 16;

#[derive(Debug, Clone, Copy)]
pub struct RoomSpec {
    pub id: u8,
    pub kind: CellKind,
    pub x0: usize,
    pub z0: usize,
    pub w: usize,
    pub h: usize,
    pub cp_id: Option<u8>,
    pub faction: Faction,
}

impl RoomSpec {
    const EMPTY: Self = Self {
        id: 0,
        kind: CellKind::Void,
        x0: 0,
        z0: 0,
        w: 0,
        h: 0,
        cp_id: None,
        faction: Faction::Neutral,
    };
}

/// Complete deterministic 2D architectural floorplan generated from a single `u64` seed
/// (100% stack-allocated, zero `Vec` monomorphization overhead).
#[derive(Debug, Clone)]
pub struct Floorplan {
    pub seed: u64,
    pub cells: [CellKind; GRID_CELLS],
    pub room_ids: [u8; GRID_CELLS],
    /// Vertical edges between `(x, z)` and `(x+1, z)` for `x in 0..GRID_W-1`.
    pub v_edges: [EdgeKind; (GRID_W - 1) * GRID_H],
    /// Horizontal edges between `(x, z)` and `(x, z+1)` for `z in 0..GRID_H-1`.
    pub h_edges: [EdgeKind; GRID_W * (GRID_H - 1)],
    pub rooms: [RoomSpec; MAX_FLOORPLAN_ROOMS],
    pub room_count: usize,
    pub cp_world_xz: [Vec2; 5],
}

const DIRS: [(isize, isize); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

#[inline(never)]
fn step_cell(x: usize, z: usize, d: usize) -> Option<(usize, usize)> {
    let (dx, dz) = DIRS[d & 3];
    let nx = x as isize + dx;
    let nz = z as isize + dz;
    if nx >= 0 && nx < GRID_W as isize && nz >= 0 && nz < GRID_H as isize {
        Some((nx as usize, nz as usize))
    } else {
        None
    }
}

impl Floorplan {
    #[inline]
    pub fn rooms(&self) -> &[RoomSpec] {
        &self.rooms[..self.room_count]
    }

    #[inline(never)]
    fn cell_at(&self, x: usize, z: usize) -> CellKind {
        self.cells
            .get(cell_idx(x, z))
            .copied()
            .unwrap_or(CellKind::Void)
    }

    #[inline(never)]
    fn rid_at(&self, x: usize, z: usize) -> u8 {
        self.room_ids.get(cell_idx(x, z)).copied().unwrap_or(0)
    }

    #[inline(never)]
    fn set_cell(&mut self, x: usize, z: usize, kind: CellKind, rid: u8) {
        let idx = cell_idx(x, z);
        if let Some(c) = self.cells.get_mut(idx) {
            *c = kind;
        }
        if let Some(r) = self.room_ids.get_mut(idx) {
            *r = rid;
        }
    }
}

#[inline]
pub const fn cell_idx(x: usize, z: usize) -> usize {
    z * GRID_W + x
}

#[inline]
const fn v_edge_idx(x: usize, z: usize) -> usize {
    z * (GRID_W - 1) + x
}

#[inline]
const fn h_edge_idx(x: usize, z: usize) -> usize {
    z * GRID_W + x
}

#[inline]
pub fn cell_center_xz(x: usize, z: usize) -> Vec2 {
    Vec2::new(
        (x as f32 - (GRID_W as f32 - 1.0) * 0.5) * CELL_SIZE,
        (z as f32 - (GRID_H as f32 - 1.0) * 0.5) * CELL_SIZE,
    )
}

#[inline]
pub fn cell_min_xz(x: usize, z: usize) -> (f32, f32) {
    let c = cell_center_xz(x, z);
    (c.x - CELL_SIZE * 0.5, c.y - CELL_SIZE * 0.5)
}

#[inline]
const fn mirror_xy(x: usize, z: usize) -> (usize, usize) {
    (GRID_W - 1 - x, GRID_H - 1 - z)
}

impl Floorplan {
    /// Deterministically generates a 180°-symmetric, 100%-connected, multi-route indoor floorplan.
    #[inline(never)]
    pub fn generate(seed: u64) -> Self {
        let mut rng = Rng::from_seed(seed ^ 0xF100_4B1A_5E25_9911);
        let mut fp = Self {
            seed,
            cells: [CellKind::Void; GRID_CELLS],
            room_ids: [0; GRID_CELLS],
            v_edges: [EdgeKind::Solid; (GRID_W - 1) * GRID_H],
            h_edges: [EdgeKind::Solid; GRID_W * (GRID_H - 1)],
            rooms: [RoomSpec::EMPTY; MAX_FLOORPLAN_ROOMS],
            room_count: 0,
            cp_world_xz: [Vec2::ZERO; 5],
        };

        // 1. Carve Central Reactor Atrium (CP C = id 2, room 1): 3x3 at (6..=8, 8..=10)
        fp.add_room(CellKind::Atrium, 6, 8, 3, 3, Some(2), Faction::Neutral);

        // 2. Carve Vanguard & Dominion Launch Hangar Bays (CP A = id 0, CP E = id 4): 3x2 at ends
        fp.add_room(CellKind::HangarBay, 6, 1, 3, 2, Some(0), Faction::Vanguard);
        fp.add_room(CellKind::HangarBay, 6, 16, 3, 2, Some(4), Faction::Dominion);

        // 3. Seed-varied Flank Wing Command Rooms (CP B = id 1, CP D = id 3): 2x2 mirrored flanks
        let bx = rng.range_usize(1, 4); // 1, 2, or 3
        let bz = rng.range_usize(4, 8); // 4, 5, 6, or 7
        fp.add_room(
            CellKind::WingCommand,
            bx,
            bz,
            2,
            2,
            Some(1),
            Faction::Vanguard,
        );
        let dx = GRID_W - 2 - bx;
        let dz = GRID_H - 2 - bz;
        fp.add_room(
            CellKind::WingCommand,
            dx,
            dz,
            2,
            2,
            Some(3),
            Faction::Dominion,
        );

        // 4. Seeded Auxiliary Side Chambers (2-3 symmetric pairs = 4-6 chambers)
        // Pair A: East-North quadrant (opposite CP B) + mirrored West-South (opposite CP D)
        let aux1_w = if rng.next_bool(0.55) { 2 } else { 1 };
        let aux1_h = 2;
        let aux1_x = rng.range_usize(10, GRID_W - aux1_w);
        let aux1_z = rng.range_usize(3, 6);
        fp.try_add_mirrored_aux(aux1_x, aux1_z, aux1_w, aux1_h);

        // Pair B: Mid-spine Guard Junction / Vestibule between Hangar Bay and Central Atrium
        let spine_var = rng.range_usize(0, 3);
        let (sp_x, sp_z, sp_w, sp_h) = match spine_var {
            0 => (6, 4, 3, 2), // Wide central checkpoint hall
            1 => (5, 5, 2, 2), // Offset west-spine guard room (mirrored east-south)
            _ => (8, 5, 2, 2), // Offset east-spine guard room (mirrored west-south)
        };
        fp.try_add_mirrored_aux(sp_x, sp_z, sp_w, sp_h);

        // Pair C: Optional Outer Flank Barracks / Server Vault in upper-west or lower-east pocket
        let aux3_candidates: [(usize, usize, usize, usize); 3] =
            [(1, 1, 2, 2), (2, 1, 2, 2), (11, 6, 2, 2)];
        let (a3x, a3z, a3w, a3h) = aux3_candidates[rng.range_usize(0, aux3_candidates.len())];
        fp.try_add_mirrored_aux(a3x, a3z, a3w, a3h);

        // 5. Carve Multi-Route Loop Corridors (every carve automatically mirrored 180 deg)
        // Route 1: Main Central Spine (Hangar A -> Atrium C -> Hangar E) with seed-varied offset
        let spine_col = match rng.range_usize(0, 3) {
            0 => 7,
            1 => 6,
            _ => 8,
        };
        fp.carve_mirrored_path((7, 2), (spine_col, 5), false);
        fp.carve_mirrored_path((spine_col, 5), (7, 8), true);

        // Route 2: Primary West Flank (Hangar A West exit -> Wing B -> Atrium C West face)
        let bend_ab = rng.next_bool(0.5);
        fp.carve_mirrored_path((6, 1), (bx, bz), bend_ab);
        let bend_bc = rng.next_bool(0.5);
        fp.carve_mirrored_path((bx + 1, bz + 1), (6, 9), bend_bc);

        // Route 3: Opposite East Bypass (Hangar A East exit -> Aux1 -> Wing D North -> Atrium East)
        let aux1_cx = aux1_x;
        let aux1_cz = aux1_z;
        fp.carve_mirrored_path((8, 2), (aux1_cx, aux1_cz), rng.next_bool(0.5));
        fp.carve_mirrored_path((aux1_cx, aux1_cz + 1), (dx, dz), rng.next_bool(0.5));
        fp.carve_mirrored_path((aux1_cx, aux1_cz + 1), (8, 8), true);

        // Route 4: Cross-wing tactical connector linking Wing B to Spine & outer perimeter loop
        let cross_z = (bz + 1).min(7);
        fp.carve_mirrored_path((bx + 1, cross_z), (7, cross_z), true);
        // Ensure every AuxRoom is stitched to the spine/corridor network with >= 2 routes
        let mut aux_anchors = [(0usize, 0usize); MAX_FLOORPLAN_ROOMS];
        let mut aux_n = 0usize;
        for r in fp.rooms() {
            if r.kind == CellKind::AuxRoom && r.z0 < GRID_H / 2 && aux_n < aux_anchors.len() {
                aux_anchors[aux_n] = (r.x0 + r.w / 2, r.z0 + r.h / 2);
                aux_n += 1;
            }
        }
        for &(ax, az) in &aux_anchors[..aux_n] {
            fp.carve_mirrored_path((ax, az), (7, az.clamp(3, 7)), true);
            if ax < 6 {
                fp.carve_mirrored_path((ax, az), (bx, bz), false);
            } else {
                fp.carve_mirrored_path((ax, az), (8, 2), false);
            }
        }

        // 6. Assign Edge Portals (Open within same room/corridor, Archway/BlastDoor on room
        //    transitions, plus WindowWalls on selected non-doorway shared walls)
        fp.assign_portals(&mut rng);

        // 7. Prune any stray dead-end corridor cells (degree <= 1) & ensure 100% connectivity
        fp.prune_dead_ends();
        fp.ensure_full_connectivity(&mut rng);

        // 8. Compute exact world CP positions from CP room centers
        //    (Hangar bays place CP plinth on the inner half so parked Starfighters have clear bay)
        for ri in 0..fp.room_count {
            let room = fp.rooms[ri];
            if let Some(cp_id) = room.cp_id {
                let c0 = cell_center_xz(room.x0, room.z0);
                let c1 = cell_center_xz(room.x0 + room.w - 1, room.z0 + room.h - 1);
                let mut pos = (c0 + c1) * 0.5;
                if room.kind == CellKind::HangarBay {
                    // Shift plinth 6m toward base interior so Launch Bay front is clear for fighter
                    pos.y += if cp_id == 0 { 6.0 } else { -6.0 };
                }
                fp.cp_world_xz[cp_id as usize] = pos;
            }
        }

        fp
    }

    #[allow(clippy::too_many_arguments)]
    fn add_room(
        &mut self,
        kind: CellKind,
        x0: usize,
        z0: usize,
        w: usize,
        h: usize,
        cp_id: Option<u8>,
        faction: Faction,
    ) -> u8 {
        if self.room_count >= MAX_FLOORPLAN_ROOMS {
            return 0;
        }
        let id = (self.room_count + 1) as u8;
        self.rooms[self.room_count] = RoomSpec {
            id,
            kind,
            x0,
            z0,
            w,
            h,
            cp_id,
            faction,
        };
        self.room_count += 1;
        for z in z0..(z0 + h) {
            for x in x0..(x0 + w) {
                self.set_cell(x, z, kind, id);
            }
        }
        id
    }

    fn can_place_rect(&self, x0: usize, z0: usize, w: usize, h: usize) -> bool {
        if x0 == 0 || z0 == 0 || x0 + w >= GRID_W || z0 + h >= GRID_H {
            return false;
        }
        for z in z0..(z0 + h) {
            for x in x0..(x0 + w) {
                if self.cell_at(x, z) != CellKind::Void {
                    return false;
                }
            }
        }
        true
    }

    fn try_add_mirrored_aux(&mut self, x0: usize, z0: usize, w: usize, h: usize) -> bool {
        let mx0 = GRID_W - x0 - w;
        let mz0 = GRID_H - z0 - h;
        // Reject overlap between original and mirrored rectangles
        let self_overlap = x0 < mx0 + w && x0 + w > mx0 && z0 < mz0 + h && z0 + h > mz0;
        if self_overlap
            || !self.can_place_rect(x0, z0, w, h)
            || !self.can_place_rect(mx0, mz0, w, h)
        {
            return false;
        }
        self.add_room(CellKind::AuxRoom, x0, z0, w, h, None, Faction::Vanguard);
        self.add_room(CellKind::AuxRoom, mx0, mz0, w, h, None, Faction::Dominion);
        true
    }

    fn carve_cell_corridor(&mut self, x: usize, z: usize) {
        if x == 0 || x >= GRID_W - 1 || z == 0 || z >= GRID_H - 1 {
            return;
        }
        for &(cx, cz) in &[(x, z), mirror_xy(x, z)] {
            if self.cell_at(cx, cz) == CellKind::Void {
                self.set_cell(cx, cz, CellKind::Corridor, 0);
            }
        }
    }

    fn carve_mirrored_path(&mut self, a: (usize, usize), b: (usize, usize), x_first: bool) {
        let (mut x, mut z) = a;
        self.carve_cell_corridor(x, z);
        for step in 0..2 {
            let move_x = (step == 0) == x_first;
            if move_x {
                while x != b.0 {
                    x = if x < b.0 { x + 1 } else { x - 1 };
                    self.carve_cell_corridor(x, z);
                }
            } else {
                while z != b.1 {
                    z = if z < b.1 { z + 1 } else { z - 1 };
                    self.carve_cell_corridor(x, z);
                }
            }
        }
    }

    #[inline(never)]
    pub fn edge_between(&self, x0: usize, z0: usize, x1: usize, z1: usize) -> EdgeKind {
        if x0 == x1 {
            self.h_edges
                .get(h_edge_idx(x0, z0.min(z1)))
                .copied()
                .unwrap_or(EdgeKind::Solid)
        } else {
            self.v_edges
                .get(v_edge_idx(x0.min(x1), z0))
                .copied()
                .unwrap_or(EdgeKind::Solid)
        }
    }

    #[inline(never)]
    fn set_edge_raw(&mut self, x0: usize, z0: usize, x1: usize, z1: usize, kind: EdgeKind) {
        if x0 == x1 {
            if let Some(e) = self.h_edges.get_mut(h_edge_idx(x0, z0.min(z1))) {
                *e = kind;
            }
        } else if let Some(e) = self.v_edges.get_mut(v_edge_idx(x0.min(x1), z0)) {
            *e = kind;
        }
    }

    fn set_edge_mirrored(&mut self, x0: usize, z0: usize, x1: usize, z1: usize, kind: EdgeKind) {
        self.set_edge_raw(x0, z0, x1, z1, kind);
        let (mx0, mz0) = mirror_xy(x0, z0);
        let (mx1, mz1) = mirror_xy(x1, z1);
        self.set_edge_raw(mx0, mz0, mx1, mz1, kind);
    }

    #[inline(never)]
    fn assign_portals(&mut self, rng: &mut Rng) {
        // 1. Open all internal edges within the same room OR between adjacent corridor cells
        for z in 0..GRID_H {
            for x in 0..GRID_W {
                if self.cell_at(x, z) == CellKind::Void {
                    continue;
                }
                let ra = self.rid_at(x, z);
                for d in [1usize, 3usize] {
                    if let Some((nx, nz)) = step_cell(x, z, d)
                        && self.cell_at(nx, nz) != CellKind::Void
                    {
                        let rb = self.rid_at(nx, nz);
                        if (ra > 0 && ra == rb) || (ra == 0 && rb == 0) {
                            self.set_edge_raw(x, z, nx, nz, EdgeKind::Open);
                        }
                    }
                }
            }
        }

        // 2. For every room face touching another carved area, open a centered doorway + optional window
        let n_rooms = self.room_count;
        for ri in 0..n_rooms {
            let room = self.rooms[ri];
            if room.kind != CellKind::Atrium && room.z0 >= GRID_H / 2 {
                continue;
            }
            for side in 0..4usize {
                if room.kind == CellKind::HangarBay
                    && ((side == 2 && room.cp_id == Some(0))
                        || (side == 3 && room.cp_id == Some(4)))
                {
                    continue;
                }
                let mut candidates = [(0usize, 0usize, 0usize, 0usize); 8];
                let mut cand_n = 0usize;
                for z in room.z0..(room.z0 + room.h) {
                    for x in room.x0..(room.x0 + room.w) {
                        if let Some((nx, nz)) = step_cell(x, z, side)
                            && self.cell_at(nx, nz) != CellKind::Void
                            && self.rid_at(nx, nz) != room.id
                            && cand_n < candidates.len()
                        {
                            candidates[cand_n] = (x, z, nx, nz);
                            cand_n += 1;
                        }
                    }
                }
                if cand_n == 0 {
                    continue;
                }
                let pick_idx = cand_n / 2;
                let (ax, az, bx, bz) = candidates[pick_idx];
                let is_blast = match room.kind {
                    CellKind::Atrium => side >= 2 || rng.next_bool(0.35),
                    CellKind::HangarBay => side >= 2 || rng.next_bool(0.45),
                    CellKind::WingCommand => side < 2 || rng.next_bool(0.50),
                    _ => rng.next_bool(0.45),
                };
                self.set_edge_mirrored(
                    ax,
                    az,
                    bx,
                    bz,
                    if is_blast {
                        EdgeKind::BlastDoor
                    } else {
                        EdgeKind::Archway
                    },
                );
                for (ci, &(wx0, wz0, wx1, wz1)) in candidates[..cand_n].iter().enumerate() {
                    if ci != pick_idx
                        && !self.edge_between(wx0, wz0, wx1, wz1).is_door()
                        && rng.next_bool(0.45)
                    {
                        self.set_edge_mirrored(wx0, wz0, wx1, wz1, EdgeKind::WindowWall);
                    }
                }
            }
        }

        // 3. Place 2 symmetric corridor security Blast Doors along straight hallways
        let mut corridor_doors = 0usize;
        for z in 3..7 {
            for x in 1..(GRID_W - 1) {
                if corridor_doors >= 2 {
                    break;
                }
                if self.cell_at(x, z) == CellKind::Corridor
                    && self.cell_at(x, z + 1) == CellKind::Corridor
                    && self.edge_between(x, z, x, z + 1) == EdgeKind::Open
                    && self.cell_at(x - 1, z) == CellKind::Void
                    && self.cell_at(x + 1, z) == CellKind::Void
                    && rng.next_bool(0.55)
                {
                    self.set_edge_mirrored(x, z, x, z + 1, EdgeKind::BlastDoor);
                    corridor_doors += 1;
                }
            }
        }
    }

    #[inline(never)]
    fn cell_passable_degree(&self, x: usize, z: usize) -> usize {
        if self.cell_at(x, z) == CellKind::Void {
            return 0;
        }
        let mut deg = 0usize;
        for d in 0..4 {
            if let Some((nx, nz)) = step_cell(x, z, d)
                && self.edge_between(x, z, nx, nz).is_passable()
            {
                deg += 1;
            }
        }
        deg
    }

    #[inline(never)]
    fn prune_dead_ends(&mut self) {
        for _ in 0..32 {
            let mut changed = false;
            for z in 1..(GRID_H - 1) {
                for x in 1..(GRID_W - 1) {
                    if self.cell_at(x, z) != CellKind::Corridor
                        || self.cell_passable_degree(x, z) > 1
                    {
                        continue;
                    }
                    let mut linked = false;
                    for d in 0..4 {
                        if let Some((nx, nz)) = step_cell(x, z, d)
                            && self.cell_at(nx, nz) != CellKind::Void
                            && !self.edge_between(x, z, nx, nz).is_passable()
                        {
                            let ek = if self.rid_at(nx, nz) > 0 {
                                EdgeKind::Archway
                            } else {
                                EdgeKind::Open
                            };
                            self.set_edge_mirrored(x, z, nx, nz, ek);
                            linked = true;
                            changed = true;
                            break;
                        }
                    }
                    if !linked {
                        for &(cx, cz) in &[(x, z), mirror_xy(x, z)] {
                            if self.cell_at(cx, cz) == CellKind::Corridor {
                                self.set_cell(cx, cz, CellKind::Void, 0);
                                for d in 0..4 {
                                    if let Some((nx, nz)) = step_cell(cx, cz, d) {
                                        self.set_edge_raw(cx, cz, nx, nz, EdgeKind::Solid);
                                    }
                                }
                            }
                        }
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// Runs BFS from CP A and opens any blocked boundary edges until 100% of carved cells are
    /// reachable and every CP room has `>= 2` distinct doorway exits.
    #[inline(never)]
    fn ensure_full_connectivity(&mut self, rng: &mut Rng) {
        let n_rooms = self.room_count;
        for ri in 0..n_rooms {
            let room = self.rooms[ri];
            if room.z0 >= GRID_H / 2 && room.kind != CellKind::Atrium {
                continue;
            }
            'fill: for z in room.z0..(room.z0 + room.h) {
                for x in room.x0..(room.x0 + room.w) {
                    if self.count_room_exits(&room) >= 2 {
                        break 'fill;
                    }
                    for d in 0..4 {
                        if let Some((nx, nz)) = step_cell(x, z, d)
                            && self.cell_at(nx, nz) != CellKind::Void
                            && self.rid_at(nx, nz) != room.id
                            && !self.edge_between(x, z, nx, nz).is_passable()
                        {
                            let dk = if rng.next_bool(0.5) {
                                EdgeKind::BlastDoor
                            } else {
                                EdgeKind::Archway
                            };
                            self.set_edge_mirrored(x, z, nx, nz, dk);
                            if self.count_room_exits(&room) >= 2 {
                                break 'fill;
                            }
                        }
                    }
                }
            }
        }

        for _ in 0..16 {
            let visited = self.bfs_from(7, 2);
            let mut bridged = false;
            'outer: for z in 1..(GRID_H - 1) {
                for x in 1..(GRID_W - 1) {
                    if self.cell_at(x, z) == CellKind::Void || visited[cell_idx(x, z)] {
                        continue;
                    }
                    for d in 0..4 {
                        if let Some((nx, nz)) = step_cell(x, z, d)
                            && visited[cell_idx(nx, nz)]
                        {
                            let ek = if self.rid_at(x, z) == 0 && self.rid_at(nx, nz) == 0 {
                                EdgeKind::Open
                            } else {
                                EdgeKind::Archway
                            };
                            self.set_edge_mirrored(x, z, nx, nz, ek);
                            bridged = true;
                            break 'outer;
                        }
                    }
                }
            }
            if !bridged {
                break;
            }
        }
    }

    #[inline(never)]
    pub fn count_room_exits(&self, room: &RoomSpec) -> usize {
        let mut count = 0usize;
        for z in room.z0..(room.z0 + room.h) {
            for x in room.x0..(room.x0 + room.w) {
                for d in 0..4 {
                    if let Some((nx, nz)) = step_cell(x, z, d)
                        && self.rid_at(nx, nz) != room.id
                        && self.edge_between(x, z, nx, nz).is_passable()
                    {
                        count += 1;
                    }
                }
            }
        }
        count
    }

    #[inline(never)]
    pub fn bfs_from(&self, sx: usize, sz: usize) -> [bool; GRID_CELLS] {
        let mut vis = [false; GRID_CELLS];
        let mut queue = [(0usize, 0usize); GRID_CELLS];
        let mut head = 0usize;
        let mut tail = 0usize;
        if self.cell_at(sx, sz) == CellKind::Void {
            return vis;
        }
        vis[cell_idx(sx, sz)] = true;
        queue[tail] = (sx, sz);
        tail += 1;
        while head < tail {
            let (x, z) = queue[head];
            head += 1;
            for d in 0..4 {
                if let Some((nx, nz)) = step_cell(x, z, d) {
                    let nidx = cell_idx(nx, nz);
                    if !vis[nidx]
                        && self.cell_at(nx, nz) != CellKind::Void
                        && self.edge_between(x, z, nx, nz).is_passable()
                    {
                        vis[nidx] = true;
                        queue[tail] = (nx, nz);
                        tail += 1;
                    }
                }
            }
        }
        vis
    }

    /// Returns a compact fingerprint of carved cells + doorways for determinism/variety tests.
    pub fn layout_signature(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &c in &self.cells {
            h ^= c as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for &e in &self.v_edges {
            h ^= e as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for &e in &self.h_edges {
            h ^= e as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }
}

#[derive(Clone, Copy)]
struct IndoorPalette {
    wall: [f32; 4],
    trim: [f32; 4],
    floor: [f32; 4],
    ceil: [f32; 4],
    accent: [f32; 4],
    light_rgb: [f32; 3],
}

const INDOOR_PALETTES: [IndoorPalette; 5] = [
    // Desert Garrison
    IndoorPalette {
        wall: [0.64, 0.56, 0.48, 1.0],
        trim: [0.30, 0.27, 0.26, 1.0],
        floor: [0.22, 0.21, 0.22, 1.0],
        ceil: [0.28, 0.26, 0.25, 1.0],
        accent: [1.0, 0.74, 0.30, 1.0],
        light_rgb: [1.0, 0.84, 0.58],
    },
    // Cryo Vault
    IndoorPalette {
        wall: [0.68, 0.74, 0.80, 1.0],
        trim: [0.24, 0.30, 0.38, 1.0],
        floor: [0.20, 0.24, 0.30, 1.0],
        ceil: [0.26, 0.31, 0.38, 1.0],
        accent: [0.26, 0.88, 1.0, 1.0],
        light_rgb: [0.68, 0.92, 1.0],
    },
    // Obsidian Stronghold
    IndoorPalette {
        wall: [0.28, 0.27, 0.30, 1.0],
        trim: [0.16, 0.15, 0.18, 1.0],
        floor: [0.14, 0.14, 0.16, 1.0],
        ceil: [0.18, 0.17, 0.20, 1.0],
        accent: [1.0, 0.46, 0.14, 1.0],
        light_rgb: [1.0, 0.64, 0.36],
    },
    // Bio-Dome Facility
    IndoorPalette {
        wall: [0.72, 0.73, 0.68, 1.0],
        trim: [0.30, 0.36, 0.34, 1.0],
        floor: [0.24, 0.27, 0.26, 1.0],
        ceil: [0.34, 0.38, 0.36, 1.0],
        accent: [0.40, 0.96, 0.70, 1.0],
        light_rgb: [0.88, 0.98, 0.88],
    },
    // Steel Foundry
    IndoorPalette {
        wall: [0.56, 0.58, 0.62, 1.0],
        trim: [0.32, 0.22, 0.24, 1.0],
        floor: [0.20, 0.20, 0.23, 1.0],
        ceil: [0.26, 0.25, 0.28, 1.0],
        accent: [1.0, 0.56, 0.28, 1.0],
        light_rgb: [1.0, 0.78, 0.56],
    },
];

#[inline]
const fn indoor_palette(biome: BiomeId) -> IndoorPalette {
    INDOOR_PALETTES[biome as usize]
}

/// Helper building an axis-aligned (`yaw = 0`) spatial `BuildingInstance` chunk inside `arch`.
struct ChunkEmitter<'a> {
    arch: &'a mut ArchitectureWorld,
    box_start: usize,
    aabb_min: Vec3,
    aabb_max: Vec3,
    is_roofed: bool,
}

// ChunkEmitter styles: 0=Wall, 1=Trim, 2=Sill, 3=Deck, 4=DecorTrim, 5=DecorGlow, 6=HangarShield
const S_WALL: u8 = 0;
const S_TRIM: u8 = 1;
const S_SILL: u8 = 2;
const S_DECK: u8 = 3;
const S_DTRIM: u8 = 4;
const S_GLOW: u8 = 5;
const S_SHIELD: u8 = 6;

impl<'a> ChunkEmitter<'a> {
    fn begin(arch: &'a mut ArchitectureWorld) -> Self {
        Self {
            box_start: arch.boxes.len(),
            arch,
            aabb_min: Vec3::splat(f32::INFINITY),
            aabb_max: Vec3::splat(f32::NEG_INFINITY),
            is_roofed: false,
        }
    }

    #[inline(never)]
    fn emit(&mut self, style: u8, min: [f32; 3], max: [f32; 3], col: &[f32; 4]) {
        const KINDS: [Option<ArchBoxKind>; 7] = [
            Some(ArchBoxKind::SolidWall),
            Some(ArchBoxKind::SolidWall),
            Some(ArchBoxKind::WindowSlit),
            Some(ArchBoxKind::FloorDeck),
            None,
            None,
            Some(ArchBoxKind::HangarShield),
        ];
        const MATS: [[f32; 4]; 7] = [
            [0.36, 0.52, 0.0, 2.0],
            [0.58, 0.36, 0.0, 2.0],
            [0.44, 0.46, 0.0, 2.0],
            [0.42, 0.44, 0.0, 2.0],
            [0.55, 0.38, 0.0, 2.0],
            [0.0, 0.9, 2.4, 3.0],
            [0.0; 4],
        ];
        let s = (style as usize).min(6);
        let bmin = Vec3::from_array(min);
        let bmax = Vec3::from_array(max);
        let center = (bmin + bmax) * 0.5;
        let scale = bmax - bmin;
        if scale.x <= 1e-4 || scale.y <= 1e-4 || scale.z <= 1e-4 {
            return;
        }
        if let Some(k) = KINDS[s] {
            if k == ArchBoxKind::FloorDeck && bmin.y >= 2.0 {
                self.is_roofed = true;
            }
            self.arch.boxes.push(ArchBox {
                min: bmin,
                max: bmax,
                kind: k,
            });
            let off = Vec3::new(0.0, BASE_FLOOR_Y, 0.0);
            self.aabb_min = self.aabb_min.min(bmin + off);
            self.aabb_max = self.aabb_max.max(bmax + off);
        }
        if col[3] > 0.01 {
            self.arch.visuals.push(RenderInstance::new(
                MeshId::Cube,
                Mat4::from_scale_rotation_translation(
                    scale,
                    Quat::IDENTITY,
                    center + Vec3::new(0.0, BASE_FLOOR_Y, 0.0),
                ),
                *col,
                MATS[s],
                s < 4,
            ));
        }
    }

    #[inline(never)]
    fn finish(self) {
        let box_len = (self.arch.boxes.len() - self.box_start) as u16;
        if box_len == 0 {
            return;
        }
        self.arch.buildings.push(BuildingInstance {
            origin: Vec3::new(0.0, BASE_FLOOR_Y, 0.0),
            yaw: 0.0,
            rot: Quat::IDENTITY,
            inv_rot: Quat::IDENTITY,
            world_aabb: Aabb::new(self.aabb_min, self.aabb_max),
            box_start: self.box_start as u16,
            box_len,
            is_roofed: self.is_roofed,
        });
    }
}

#[inline(never)]
fn push_room_light(
    arch: &mut ArchitectureWorld,
    x: f32,
    dy: f32,
    z: f32,
    rad: f32,
    rgb: [f32; 3],
    inten: f32,
) {
    arch.lights.push(PointLight::new(
        Vec3::new(x, BASE_FLOOR_Y + dy, z),
        rad,
        rgb,
        inten,
    ));
}

/// Emits a complete, airtight, lit, NavGraph-routed `ArchitectureWorld` from a `Floorplan`.
#[inline(never)]
pub fn build_indoor_base(map: &MapSpec) -> ArchitectureWorld {
    let fp = Floorplan::generate(map.seed);
    let pal = indoor_palette(map.biome);
    let mut rng = Rng::from_seed(map.seed ^ 0x5EED_B45E_F100);
    let mut arch = ArchitectureWorld {
        is_indoor_base: true,
        ..ArchitectureWorld::default()
    };

    const VAN_GLOW: [f32; 4] = [0.22, 0.78, 1.0, 1.0];
    const DOM_GLOW: [f32; 4] = [1.0, 0.30, 0.22, 1.0];
    const ZERO_COL: [f32; 4] = [0.0; 4];

    let zone_glow = |gz: usize| -> [f32; 4] {
        if gz <= 6 {
            VAN_GLOW
        } else if gz >= 12 {
            DOM_GLOW
        } else {
            pal.accent
        }
    };

    // 1. Emit Room Chunks (1 BuildingInstance per room: floor, ceiling, ribs, cover, lights)
    for room in fp.rooms() {
        let (x0, z0) = cell_min_xz(room.x0, room.z0);
        let x1 = x0 + (room.w as f32) * CELL_SIZE;
        let z1 = z0 + (room.h as f32) * CELL_SIZE;
        let cx = (x0 + x1) * 0.5;
        let cz = (z0 + z1) * 0.5;
        let ceil = room.kind.ceiling_height();

        arch.floorplan_rects.push(FloorplanRect {
            min_x: x0,
            min_z: z0,
            max_x: x1,
            max_z: z1,
            kind: room.kind as u8,
        });

        let (r_glow, r_light_rgb) = match room.faction {
            Faction::Vanguard => (VAN_GLOW, [0.52, 0.84, 1.0]),
            Faction::Dominion => (DOM_GLOW, [1.0, 0.54, 0.44]),
            Faction::Neutral => (pal.accent, pal.light_rgb),
        };

        let mut em = ChunkEmitter::begin(&mut arch);
        em.emit(
            S_DECK,
            [x0 - 0.2, -1.2, z0 - 0.2],
            [x1 + 0.2, 0.12, z1 + 0.2],
            &pal.floor,
        );
        em.emit(
            S_DECK,
            [x0 - 0.4, ceil, z0 - 0.4],
            [x1 + 0.4, ceil + 0.72, z1 + 0.4],
            &pal.ceil,
        );

        match room.kind {
            CellKind::Atrium => {
                for &(sx, sz) in &[(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                    let (px, pz) = (cx + sx * 15.4, cz + sz * 15.4);
                    em.emit(
                        S_TRIM,
                        [px - 1.05, 0.0, pz - 1.05],
                        [px + 1.05, ceil, pz + 1.05],
                        &pal.trim,
                    );
                    em.emit(
                        S_GLOW,
                        [px - sx * 1.14, 1.0, pz - 0.22],
                        [px - sx * 1.02, ceil - 1.2, pz + 0.22],
                        &pal.accent,
                    );
                }
                for &rz in &[-10.5f32, -3.5, 3.5, 10.5] {
                    em.emit(
                        S_DTRIM,
                        [x0 + 0.5, ceil - 0.85, cz + rz - 0.45],
                        [x1 - 0.5, ceil, cz + rz + 0.45],
                        &pal.trim,
                    );
                }
                for &rx in &[-10.5f32, 10.5] {
                    em.emit(
                        S_DTRIM,
                        [cx + rx - 0.45, ceil - 0.70, z0 + 0.5],
                        [cx + rx + 0.45, ceil, z1 - 0.5],
                        &pal.trim,
                    );
                }
                for &(lx, lz) in &[(-6.0f32, 0.0f32), (6.0, 0.0), (0.0, -6.0), (0.0, 6.0)] {
                    em.emit(
                        S_GLOW,
                        [cx + lx - 2.6, ceil - 0.16, cz + lz - 2.6],
                        [cx + lx + 2.6, ceil - 0.02, cz + lz + 2.6],
                        &pal.accent,
                    );
                }
                for &(ox, oz, w, d) in &[
                    (-9.2f32, -5.6f32, 3.6f32, 1.1f32),
                    (9.2, 5.6, 3.6, 1.1),
                    (-5.6, 9.2, 1.1, 3.6),
                    (5.6, -9.2, 1.1, 3.6),
                ] {
                    em.emit(
                        S_SILL,
                        [cx + ox - w * 0.5, 0.0, cz + oz - d * 0.5],
                        [cx + ox + w * 0.5, 1.24, cz + oz + d * 0.5],
                        &pal.trim,
                    );
                }
                for &s in &[-1.0f32, 1.0] {
                    let g = if s < 0.0 { &VAN_GLOW } else { &DOM_GLOW };
                    em.emit(
                        S_GLOW,
                        [cx - 0.18, 0.13, cz + s * 7.5],
                        [cx + 0.18, 0.18, cz + s * 17.5],
                        g,
                    );
                    em.emit(
                        S_GLOW,
                        [cx + s * 7.5, 0.13, cz - 0.18],
                        [cx + s * 17.5, 0.18, cz + 0.18],
                        &pal.accent,
                    );
                }
            }
            CellKind::HangarBay => {
                let is_van = room.cp_id == Some(0);
                let mouth_z = if is_van { z0 } else { z1 };
                let ship_z = if is_van { z0 + 7.4 } else { z1 - 7.4 };
                em.emit(
                    S_TRIM,
                    [x0 - 0.3, -1.2, mouth_z - 0.6],
                    [cx - HANGAR_MOUTH_HALF_W, ceil + 0.72, mouth_z + 0.6],
                    &pal.trim,
                );
                em.emit(
                    S_TRIM,
                    [cx + HANGAR_MOUTH_HALF_W, -1.2, mouth_z - 0.6],
                    [x1 + 0.3, ceil + 0.72, mouth_z + 0.6],
                    &pal.trim,
                );
                em.emit(
                    S_TRIM,
                    [cx - HANGAR_MOUTH_HALF_W, HANGAR_MOUTH_H, mouth_z - 0.6],
                    [cx + HANGAR_MOUTH_HALF_W, ceil + 0.72, mouth_z + 0.6],
                    &pal.trim,
                );
                em.emit(
                    S_GLOW,
                    [
                        cx - HANGAR_MOUTH_HALF_W + 0.2,
                        HANGAR_MOUTH_H - 0.32,
                        mouth_z - 0.66,
                    ],
                    [
                        cx + HANGAR_MOUTH_HALF_W - 0.2,
                        HANGAR_MOUTH_H - 0.04,
                        mouth_z + 0.66,
                    ],
                    &r_glow,
                );
                em.emit(
                    S_SHIELD,
                    [cx - HANGAR_MOUTH_HALF_W, 0.0, mouth_z - 0.35],
                    [cx + HANGAR_MOUTH_HALF_W, HANGAR_MOUTH_H, mouth_z + 0.35],
                    &ZERO_COL,
                );
                for &rx in &[-12.0f32, -4.0, 4.0, 12.0] {
                    em.emit(
                        S_DTRIM,
                        [cx + rx - 0.4, ceil - 0.75, z0 + 0.5],
                        [cx + rx + 0.4, ceil, z1 - 0.5],
                        &pal.trim,
                    );
                }
                for &sx in &[-5.8f32, 5.8] {
                    em.emit(
                        S_GLOW,
                        [cx + sx - 0.16, 0.13, z0 + 1.0],
                        [cx + sx + 0.16, 0.18, z1 - 1.0],
                        &r_glow,
                    );
                }
                for &sx in &[-13.2f32, 13.2] {
                    em.emit(
                        S_SILL,
                        [cx + sx - 1.6, 0.0, cz - 2.2],
                        [cx + sx + 1.6, 1.22, cz + 2.2],
                        &pal.trim,
                    );
                }
                em.arch.hangar_bays[usize::from(!is_van)] = Some(HangarBaySpec {
                    faction: room.faction,
                    min: Vec3::new(x0, BASE_FLOOR_Y, z0),
                    max: Vec3::new(x1, BASE_FLOOR_Y + ceil, z1),
                    mouth_center: Vec3::new(cx, BASE_FLOOR_Y + HANGAR_MOUTH_H * 0.5, mouth_z),
                    mouth_half_w: HANGAR_MOUTH_HALF_W,
                    mouth_half_h: HANGAR_MOUTH_H * 0.5,
                    launch_dir: if is_van { Vec3::NEG_Z } else { Vec3::Z },
                    ship_spawn: Vec3::new(cx, BASE_FLOOR_Y + 2.4, ship_z),
                });
            }
            CellKind::WingCommand => {
                em.emit(
                    S_DTRIM,
                    [x0 + 0.5, ceil - 0.65, cz - 0.35],
                    [x1 - 0.5, ceil, cz + 0.35],
                    &pal.trim,
                );
                em.emit(
                    S_GLOW,
                    [cx - 4.2, ceil - 0.16, cz - 0.28],
                    [cx + 4.2, ceil - 0.02, cz + 0.28],
                    &r_glow,
                );
                for &oz in &[-3.4f32, 3.4] {
                    em.emit(
                        S_SILL,
                        [cx - 1.7, 0.0, cz + oz - 0.55],
                        [cx + 1.7, 1.22, cz + oz + 0.55],
                        &pal.trim,
                    );
                }
            }
            CellKind::AuxRoom => {
                em.emit(
                    S_GLOW,
                    [cx - 2.6, ceil - 0.16, cz - 0.24],
                    [cx + 2.6, ceil - 0.02, cz + 0.24],
                    &r_glow,
                );
                if room.w == 2 && room.h == 2 {
                    if rng.next_bool(0.5) {
                        em.emit(
                            S_TRIM,
                            [cx - 1.5, 0.0, cz - 1.5],
                            [cx + 1.5, ceil, cz + 1.5],
                            &pal.trim,
                        );
                    } else {
                        em.emit(
                            S_SILL,
                            [cx - 2.4, 0.0, cz - 0.75],
                            [cx + 2.4, 1.24, cz + 0.75],
                            &pal.trim,
                        );
                    }
                } else if room.w >= 3 && room.h >= 2 {
                    for &ox in &[-4.2f32, 4.2] {
                        em.emit(
                            S_SILL,
                            [cx + ox - 1.2, 0.0, cz - 0.65],
                            [cx + ox + 1.2, 1.22, cz + 0.65],
                            &pal.trim,
                        );
                    }
                } else {
                    em.emit(
                        S_SILL,
                        [x0 + 0.6, 0.0, cz - 1.2],
                        [x0 + 2.2, 1.20, cz + 1.2],
                        &pal.trim,
                    );
                }
            }
            CellKind::Corridor | CellKind::Void => {}
        }
        em.finish();

        match room.kind {
            CellKind::Atrium => {
                push_room_light(&mut arch, cx, ceil - 2.2, cz, 42.0, pal.light_rgb, 5.2);
                for &(ox, oz) in &[(-11.0f32, -11.0f32), (11.0, 11.0)] {
                    push_room_light(&mut arch, cx + ox, 6.5, cz + oz, 28.0, pal.light_rgb, 3.4);
                }
            }
            CellKind::HangarBay => {
                for &ox in &[-8.5f32, 8.5] {
                    push_room_light(&mut arch, cx + ox, 9.2, cz, 34.0, r_light_rgb, 4.2);
                }
            }
            CellKind::WingCommand => {
                push_room_light(&mut arch, cx, ceil - 1.8, cz, 30.0, r_light_rgb, 4.0)
            }
            CellKind::AuxRoom => {
                push_room_light(&mut arch, cx, ceil - 1.6, cz, 24.0, r_light_rgb, 3.2)
            }
            _ => {}
        }
    }

    // 2. Merge Corridor Cells into Horizontal Runs
    for z in 1..(GRID_H - 1) {
        let mut x = 1usize;
        while x < GRID_W - 1 {
            if fp.cell_at(x, z) != CellKind::Corridor {
                x += 1;
                continue;
            }
            let x_start = x;
            while x + 1 < GRID_W - 1 && fp.cell_at(x + 1, z) == CellKind::Corridor {
                x += 1;
            }
            let x_end = x;
            let (rx0, rz0) = cell_min_xz(x_start, z);
            let rx1 = rx0 + ((x_end - x_start + 1) as f32) * CELL_SIZE;
            let rz1 = rz0 + CELL_SIZE;
            let (rcx, rcz) = ((rx0 + rx1) * 0.5, (rz0 + rz1) * 0.5);
            let gcol = zone_glow(z);

            arch.floorplan_rects.push(FloorplanRect {
                min_x: rx0,
                min_z: rz0,
                max_x: rx1,
                max_z: rz1,
                kind: CellKind::Corridor as u8,
            });

            let mut em = ChunkEmitter::begin(&mut arch);
            em.emit(
                S_DECK,
                [rx0 - 0.15, -1.2, rz0 - 0.15],
                [rx1 + 0.15, 0.12, rz1 + 0.15],
                &pal.floor,
            );
            em.emit(
                S_DECK,
                [rx0 - 0.25, CEIL_CORRIDOR, rz0 - 0.25],
                [rx1 + 0.25, CEIL_CORRIDOR + 0.65, rz1 + 0.25],
                &pal.ceil,
            );
            em.emit(
                S_GLOW,
                [rx0 + 1.2, CEIL_CORRIDOR - 0.14, rcz - 0.20],
                [rx1 - 1.2, CEIL_CORRIDOR - 0.02, rcz + 0.20],
                &gcol,
            );
            em.emit(
                S_GLOW,
                [rx0 + 1.2, 0.13, rcz - 0.14],
                [rx1 - 1.2, 0.17, rcz + 0.14],
                &gcol,
            );
            for gx in x_start..=x_end {
                let cc = cell_center_xz(gx, z);
                em.emit(
                    S_DTRIM,
                    [cc.x - 0.28, CEIL_CORRIDOR - 0.52, rz0 + 0.3],
                    [cc.x + 0.28, CEIL_CORRIDOR, rz1 - 0.3],
                    &pal.trim,
                );
            }
            em.finish();

            if arch.lights.len() < 30 && (x_end > x_start || z % 3 == 0) {
                push_room_light(
                    &mut arch,
                    rcx,
                    CEIL_CORRIDOR - 1.2,
                    rcz,
                    24.0,
                    [
                        clamp(gcol[0] * 0.55 + 0.45, 0.0, 1.0),
                        clamp(gcol[1] * 0.55 + 0.45, 0.0, 1.0),
                        clamp(gcol[2] * 0.55 + 0.45, 0.0, 1.0),
                    ],
                    3.0,
                );
            }
            x += 1;
        }
    }

    // -------------------------------------------------------------------------
    // 3. Emit Airtight Perimeter Walls, Partition Walls, Archways, Blast Doors & Windows
    //    Streamed directly into 4 spatial quadrant chunks (zero intermediate Vec<WallTask>!)
    // -------------------------------------------------------------------------
    for quad in 0..4usize {
        let mut em = ChunkEmitter::begin(&mut arch);
        // Vertical boundaries (between x-1 and x, wall runs along Z)
        for z in 0..GRID_H {
            for x in 0..=GRID_W {
                let left = if x > 0 {
                    fp.cells[cell_idx(x - 1, z)]
                } else {
                    CellKind::Void
                };
                let right = if x < GRID_W {
                    fp.cells[cell_idx(x, z)]
                } else {
                    CellKind::Void
                };
                if left == CellKind::Void && right == CellKind::Void {
                    continue;
                }
                let edge = if left != CellKind::Void && right != CellKind::Void {
                    fp.v_edges[v_edge_idx(x - 1, z)]
                } else {
                    EdgeKind::Solid
                };
                if edge == EdgeKind::Open {
                    continue;
                }
                let (bx, bz0) = if x < GRID_W {
                    cell_min_xz(x, z)
                } else {
                    let (lx, lz) = cell_min_xz(x - 1, z);
                    (lx + CELL_SIZE, lz)
                };
                let q = usize::from(bx >= 0.0) + usize::from(bz0 + CELL_SIZE * 0.5 >= 0.0) * 2;
                if q != quad {
                    continue;
                }
                emit_wall_edge(
                    &mut em,
                    false,
                    bx,
                    bz0,
                    bz0 + CELL_SIZE,
                    left.ceiling_height().max(right.ceiling_height()),
                    edge,
                    &pal,
                    zone_glow(z),
                );
            }
        }
        // Horizontal boundaries (between z-1 and z, wall runs along X)
        for z in 0..=GRID_H {
            for x in 0..GRID_W {
                let north = if z > 0 {
                    fp.cells[cell_idx(x, z - 1)]
                } else {
                    CellKind::Void
                };
                let south = if z < GRID_H {
                    fp.cells[cell_idx(x, z)]
                } else {
                    CellKind::Void
                };
                if north == CellKind::Void && south == CellKind::Void {
                    continue;
                }
                if (z == 1 && (6..=8).contains(&x) && south == CellKind::HangarBay)
                    || (z == 18 && (6..=8).contains(&x) && north == CellKind::HangarBay)
                {
                    continue;
                }
                let edge = if north != CellKind::Void && south != CellKind::Void {
                    fp.h_edges[h_edge_idx(x, z - 1)]
                } else {
                    EdgeKind::Solid
                };
                if edge == EdgeKind::Open {
                    continue;
                }
                let (bx0, bz) = if z < GRID_H {
                    cell_min_xz(x, z)
                } else {
                    let (lx, lz) = cell_min_xz(x, z - 1);
                    (lx, lz + CELL_SIZE)
                };
                let q = usize::from(bx0 + CELL_SIZE * 0.5 >= 0.0) + usize::from(bz >= 0.0) * 2;
                if q != quad {
                    continue;
                }
                emit_wall_edge(
                    &mut em,
                    true,
                    bz,
                    bx0,
                    bx0 + CELL_SIZE,
                    north.ceiling_height().max(south.ceiling_height()),
                    edge,
                    &pal,
                    zone_glow(z.min(GRID_H - 1)),
                );
            }
        }
        em.finish();
    }

    // -------------------------------------------------------------------------
    // 4. Build Exact Room-to-Room & Doorway-Centered NavGraph (nodes 0..5 = CPs)
    // -------------------------------------------------------------------------
    build_indoor_navgraph(&fp, &mut arch);

    arch
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn emit_wall_edge(
    em: &mut ChunkEmitter<'_>,
    axis_x: bool,
    pos: f32,
    span0: f32,
    span1: f32,
    ceil: f32,
    edge: EdgeKind,
    pal: &IndoorPalette,
    glow: [f32; 4],
) {
    let mid = (span0 + span1) * 0.5;
    let top = ceil + 0.72;
    let mut put = |style: u8, s0: f32, s1: f32, y0: f32, y1: f32, half_t: f32, col: &[f32; 4]| {
        let (mn, mx) = if axis_x {
            ([s0, y0, pos - half_t], [s1, y1, pos + half_t])
        } else {
            ([pos - half_t, y0, s0], [pos + half_t, y1, s1])
        };
        em.emit(style, mn, mx, col);
    };
    match edge {
        EdgeKind::Solid => put(
            S_WALL,
            span0 - 0.15,
            span1 + 0.15,
            -1.2,
            top,
            WALL_HALF_T,
            &pal.wall,
        ),
        EdgeKind::Archway | EdgeKind::BlastDoor => {
            let hw = DOOR_CLEAR_W * 0.5;
            put(
                S_WALL,
                span0 - 0.15,
                mid - hw,
                -1.2,
                top,
                WALL_HALF_T,
                &pal.wall,
            );
            put(
                S_WALL,
                mid + hw,
                span1 + 0.15,
                -1.2,
                top,
                WALL_HALF_T,
                &pal.wall,
            );
            put(
                S_TRIM,
                mid - hw - 0.1,
                mid + hw + 0.1,
                DOOR_CLEAR_H,
                top,
                WALL_HALF_T + 0.06,
                &pal.trim,
            );
            if edge == EdgeKind::BlastDoor {
                let world_center = if axis_x {
                    Vec3::new(mid, BASE_FLOOR_Y, pos)
                } else {
                    Vec3::new(pos, BASE_FLOOR_Y, mid)
                };
                em.arch.blast_doors.push(BlastDoor::new(
                    world_center,
                    axis_x,
                    DOOR_CLEAR_W,
                    DOOR_CLEAR_H,
                    WALL_HALF_T * 1.45,
                ));
            } else {
                put(
                    S_GLOW,
                    mid - hw + 0.25,
                    mid + hw - 0.25,
                    DOOR_CLEAR_H - 0.18,
                    DOOR_CLEAR_H + 0.02,
                    WALL_HALF_T + 0.14,
                    &glow,
                );
            }
        }
        EdgeKind::WindowWall => {
            let hw = 3.4;
            put(
                S_WALL,
                span0 - 0.15,
                mid - hw,
                -1.2,
                top,
                WALL_HALF_T,
                &pal.wall,
            );
            put(
                S_WALL,
                mid + hw,
                span1 + 0.15,
                -1.2,
                top,
                WALL_HALF_T,
                &pal.wall,
            );
            put(
                S_SILL,
                mid - hw,
                mid + hw,
                0.0,
                1.18,
                WALL_HALF_T,
                &pal.trim,
            );
            put(
                S_TRIM,
                mid - hw - 0.1,
                mid + hw + 0.1,
                3.15,
                top,
                WALL_HALF_T,
                &pal.trim,
            );
        }
        EdgeKind::Open => {}
    }
}

#[inline(never)]
fn build_indoor_navgraph(fp: &Floorplan, arch: &mut ArchitectureWorld) {
    // Nodes 0..5: exact 5 Command Post centers
    for (cp_id, &xz) in fp.cp_world_xz.iter().enumerate() {
        arch.nav.push_node_pub(
            Vec3::new(xz.x, BASE_FLOOR_Y + 0.12, xz.y),
            Some(cp_id as u8),
            true,
        );
    }

    // Create 1 NavNode per carved cell (skipping none so every cell has exact local routing;
    // max carved cells ~105 + ~35 doorways + 5 CPs = ~145 <= MAX_NAV_NODES 254!)
    let mut cell_node = [u8::MAX; GRID_CELLS];
    for z in 1..(GRID_H - 1) {
        for x in 1..(GRID_W - 1) {
            let idx = cell_idx(x, z);
            if fp.cells[idx] == CellKind::Void {
                continue;
            }
            // Skip the exact Starfighter parking spot inside Launch Hangar Bays so AI routes around ships
            if x == 7 && (z == 1 || z == 17) {
                continue;
            }
            let c = cell_center_xz(x, z);
            let pos = Vec3::new(c.x, BASE_FLOOR_Y + 0.12, c.y);
            if let Some(nid) = arch.nav.push_node_pub(pos, None, true) {
                cell_node[idx] = nid;
            }
        }
    }

    // Link each CP node to all cells inside its CP room (preferring unobstructed centers)
    for room in fp.rooms() {
        if let Some(cp_id) = room.cp_id {
            for z in room.z0..(room.z0 + room.h) {
                for x in room.x0..(room.x0 + room.w) {
                    let nid = cell_node[cell_idx(x, z)];
                    if nid != u8::MAX {
                        arch.nav.push_edge_pub(cp_id, nid, 1.0);
                    }
                }
            }
        }
    }

    // Link adjacent carved cells across Open edges directly, and across Doorways/BlastDoors
    // through an explicit doorway-midpoint NavNode so AI always centers cleanly on doorways!
    let mut link_pair = |ax: usize, az: usize, bx: usize, bz: usize, edge: EdgeKind| {
        let na = cell_node[cell_idx(ax, az)];
        let nb = cell_node[cell_idx(bx, bz)];
        if na == u8::MAX || nb == u8::MAX || !edge.is_passable() {
            return;
        }
        if edge.is_door() && arch.nav.nodes.len() < MAX_NAV_NODES {
            let ca = cell_center_xz(ax, az);
            let cb = cell_center_xz(bx, bz);
            let mid = (ca + cb) * 0.5;
            if let Some(d_nid) =
                arch.nav
                    .push_node_pub(Vec3::new(mid.x, BASE_FLOOR_Y + 0.12, mid.y), None, true)
            {
                let w = if edge == EdgeKind::BlastDoor {
                    1.08
                } else {
                    1.0
                };
                arch.nav.push_edge_pub(na, d_nid, w);
                arch.nav.push_edge_pub(d_nid, nb, w);
                return;
            }
        }
        arch.nav.push_edge_pub(na, nb, 1.0);
    };

    for z in 1..(GRID_H - 1) {
        for x in 1..(GRID_W - 1) {
            if fp.cells[cell_idx(x, z)] == CellKind::Void {
                continue;
            }
            if x + 1 < GRID_W - 1 && fp.cells[cell_idx(x + 1, z)] != CellKind::Void {
                let e = fp.v_edges[v_edge_idx(x, z)];
                link_pair(x, z, x + 1, z, e);
            }
            if z + 1 < GRID_H - 1 && fp.cells[cell_idx(x, z + 1)] != CellKind::Void {
                let e = fp.h_edges[h_edge_idx(x, z)];
                link_pair(x, z, x, z + 1, e);
            }
        }
    }

    arch.nav.build_routing_tables();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain_math::{MapArchetype, MapOverrides};
    use crate::world::architecture::MAX_ARCH_VISUALS;

    #[test]
    fn indoor_floorplan_determinism_and_seed_variety() {
        let a = Floorplan::generate(42);
        let b = Floorplan::generate(42);
        assert_eq!(a.layout_signature(), b.layout_signature());
        assert_eq!(a.room_count, b.room_count);
        assert_eq!(a.cp_world_xz, b.cp_world_xz);

        let seeds = [42u64, 7, 1337, 99, 2025];
        let mut sigs = Vec::new();
        for &s in &seeds {
            let fp = Floorplan::generate(s);
            assert!(fp.room_count >= 7, "seed {s}: expected >= 7 carved rooms");
            sigs.push(fp.layout_signature());
        }
        sigs.sort_unstable();
        sigs.dedup();
        assert!(
            sigs.len() >= 4,
            "different seeds must produce genuinely distinct procedural floorplans, got {} unique",
            sigs.len()
        );
    }

    #[test]
    fn indoor_floorplan_connectivity_symmetry_loops_and_zero_dead_ends_across_10_seeds() {
        let seeds = [1u64, 7, 19, 42, 77, 99, 256, 777, 1337, 2025];
        for &s in &seeds {
            let fp = Floorplan::generate(s);

            // 1. Exact 180-degree rotational symmetry
            for z in 0..GRID_H {
                for x in 0..GRID_W {
                    let (mx, mz) = mirror_xy(x, z);
                    assert_eq!(
                        fp.cells[cell_idx(x, z)],
                        fp.cells[cell_idx(mx, mz)],
                        "seed {s}: broken 180-deg symmetry at ({x},{z})"
                    );
                }
            }
            assert!((fp.cp_world_xz[0] + fp.cp_world_xz[4]).length() < 0.1);
            assert!((fp.cp_world_xz[1] + fp.cp_world_xz[3]).length() < 0.1);
            assert!(fp.cp_world_xz[2].length() < 0.1);

            // 2. BFS from CP A reaches 100% of carved cells and all 5 CPs
            let vis = fp.bfs_from(7, 2);
            let mut carved_count = 0usize;
            for z in 0..GRID_H {
                for x in 0..GRID_W {
                    let idx = cell_idx(x, z);
                    if fp.cells[idx] != CellKind::Void {
                        carved_count += 1;
                        assert!(
                            vis[idx],
                            "seed {s}: carved cell ({x},{z}) unreachable from CP A!"
                        );
                    }
                    // 3. Zero dead-end corridor cells
                    if fp.cells[idx] == CellKind::Corridor {
                        assert!(
                            fp.cell_passable_degree(x, z) >= 2,
                            "seed {s}: dead-end corridor stub at ({x},{z})"
                        );
                    }
                }
            }
            assert!(
                carved_count >= 60,
                "seed {s}: too few carved cells ({carved_count})"
            );

            // 4. Every CP room has >= 2 distinct doorway exits (no single-choke spawn traps!)
            for room in fp.rooms() {
                if let Some(cp_id) = room.cp_id {
                    let exits = fp.count_room_exits(room);
                    assert!(
                        exits >= 2,
                        "seed {s}: CP {cp_id} has only {exits} exit(s), need >= 2"
                    );
                }
            }
        }
    }

    #[test]
    fn indoor_base_walkability_clearance_ceiling_navgraph_and_subfloor_invariants() {
        for &seed in &[42u64, 7, 1337, 99, 2025] {
            let map = MapSpec::generate(
                seed,
                MapOverrides {
                    archetype: Some(MapArchetype::IndoorBase),
                    ..MapOverrides::default()
                },
            );
            let arch = build_indoor_base(&map);
            assert!(arch.is_indoor_base);
            assert!(
                arch.blast_doors.len() >= 4,
                "seed {seed}: need >= 4 BlastDoors"
            );
            assert!(
                arch.visuals.len() <= MAX_ARCH_VISUALS,
                "seed {seed}: visual count {} exceeded cap {MAX_ARCH_VISUALS}",
                arch.visuals.len()
            );
            assert!(arch.hangar_bays[0].is_some() && arch.hangar_bays[1].is_some());
            const {
                assert!(DOOR_CLEAR_W >= 5.0 && CEIL_CORRIDOR >= 6.0);
            }

            // Zero outdoor terrain pokes above BASE_FLOOR_Y anywhere inside the base footprint
            for xi in -12..=12 {
                for zi in -14..=14 {
                    let x = (xi as f32) * 10.0;
                    let z = (zi as f32) * 10.0;
                    let th = map.terrain_height(x, z);
                    assert!(
                        th < BASE_FLOOR_Y - 0.4,
                        "seed {seed}: terrain poked up ({th}) at ({x},{z}) inside base"
                    );
                }
            }

            // All 5 CP centers sit on solid interior floor decks and clear of solid walls
            for cp in &map.command_posts {
                let fy = arch
                    .ground_floor_y(cp.x, cp.z)
                    .expect("CP must sit on interior floor deck");
                assert!((fy - (BASE_FLOOR_Y + 0.12)).abs() < 0.05);
                let p = Vec3::new(cp.x, fy, cp.z);
                assert!(
                    !arch.overlaps_solid(p, 0.65, 1.85),
                    "seed {seed}: CP {} overlaps solid collider",
                    cp.id
                );
                let ceil = arch
                    .ceiling_limit_y(p, 0.65)
                    .expect("CP must have airtight overhead ceiling");
                assert!(ceil - fy >= 6.0);
            }

            // NavGraph connects CP 0 -> all other CPs (1..5) with finite paths
            for goal_cp in 1..5usize {
                assert!(
                    arch.nav.dist_to_cp[0][goal_cp].is_finite(),
                    "seed {seed}: NavGraph unreachable CP 0 -> CP {goal_cp}"
                );
                let mut cur = 0usize;
                let mut reached = false;
                for _ in 0..80 {
                    let hop = arch.nav.next_hop[cur][goal_cp];
                    assert_ne!(hop, u8::MAX);
                    cur = hop as usize;
                    if arch.nav.nodes[cur].cp_id == Some(goal_cp as u8) {
                        reached = true;
                        break;
                    }
                }
                assert!(
                    reached,
                    "seed {seed}: NavGraph failed routing CP 0 -> CP {goal_cp}"
                );
            }
        }
    }
}
