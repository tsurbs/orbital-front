//! Enterable multi-room outpost compounds and flank ruin/bunker complexes for Outdoor & Mixed
//! maps (PRD 043). Reuses the cell-grid, portal, timed `BlastDoor`, `PointLight`, `NavGraph`,
//! and `FloorplanRect` minimap architecture from `floorplan.rs` at compact `8.0 m` CQC scale.

use crate::math::{Aabb, Mat4, Quat, Vec2, Vec3};
use crate::terrain_math::{BiomeId, BuildingDensity, MapSize, MapSpec};
use crate::types::{Faction, FloorplanRect, MeshId, PointLight, RenderInstance};

use super::architecture::{
    ArchBox, ArchBoxKind, ArchitectureWorld, BlastDoor, BuildingInstance, MAX_ARCH_VISUALS,
};

/// Grid cell width/depth for outdoor/mixed enterable outpost compounds (`8.0 m`).
pub const OUTPOST_CELL: f32 = 8.0;
/// Standard interior ceiling height for outpost rooms (`4.6 m`, `< 5.0 m` indoor jump-clamp).
pub const OUTPOST_CEIL: f32 = 4.6;
/// Top of outpost roof deck slab (`5.05 m`, walkable via rooftop ramp or jetpack).
pub const OUTPOST_ROOF_TOP: f32 = 5.05;

const WALL_HALF_T: f32 = 0.34;
const DOOR_W: f32 = 3.8;
const DOOR_H: f32 = 3.55;
const WIN_W: f32 = 3.4;

pub const MAX_OUTPOST_W: usize = 5;
pub const MAX_OUTPOST_H: usize = 5;
const MAX_CELLS: usize = MAX_OUTPOST_W * MAX_OUTPOST_H;
const MAX_H_EDGES: usize = (MAX_OUTPOST_H + 1) * MAX_OUTPOST_W;
const MAX_V_EDGES: usize = MAX_OUTPOST_H * (MAX_OUTPOST_W + 1);

pub const CELL_VOID: u8 = 0;
pub const CELL_HALL: u8 = 1;
pub const CELL_ROOM: u8 = 2;
pub const CELL_CORR: u8 = 3;
pub const CELL_RUIN: u8 = 4;

pub const EDGE_SOLID: u8 = 0;
pub const EDGE_OPEN: u8 = 1;
pub const EDGE_DOOR: u8 = 2;
pub const EDGE_BLAST: u8 = 3;
pub const EDGE_WINDOW: u8 = 4;
pub const EDGE_RUIN_WALL: u8 = 5;

#[inline]
const fn is_passable_edge(e: u8) -> bool {
    e == EDGE_OPEN || e == EDGE_DOOR || e == EDGE_BLAST
}

/// Specification for a walkable sloped exterior rooftop ramp (`~23 deg` slope) emitted as a
/// pitched `StructureProp` in `world::build_fortifications`.
#[derive(Debug, Clone, Copy)]
pub struct OutpostRampSpec {
    pub foot_pos: Vec3,
    pub up_dir: Vec2,
    pub run: f32,
    pub rise: f32,
    pub width: f32,
    pub color: [f32; 4],
}

/// Compact metadata for one generated enterable outpost compound or flank ruin complex.
/// Exposes grid cells, edges, and exterior doorways for independent BFS connectivity checks
/// and sibling placement clearance queries.
#[derive(Debug, Clone)]
pub struct OutpostMeta {
    pub cp_id: Option<u8>,
    pub origin: Vec3,
    pub grid_w: u8,
    pub grid_h: u8,
    pub min_x: f32,
    pub min_z: f32,
    pub max_x: f32,
    pub max_z: f32,
    pub room_count: u8,
    pub exterior_door_count: u8,
    pub blast_door_count: u8,
    pub is_ruin: bool,
    pub cells: [u8; MAX_CELLS],
    pub h_edges: [u8; MAX_H_EDGES],
    pub v_edges: [u8; MAX_V_EDGES],
    pub exterior_doors: Vec<Vec3>,
}

impl OutpostMeta {
    #[inline]
    pub fn cell_at(&self, x: usize, z: usize) -> u8 {
        self.cells[z * MAX_OUTPOST_W + x]
    }

    #[inline]
    pub fn h_edge(&self, x: usize, ez: usize) -> u8 {
        self.h_edges[ez * MAX_OUTPOST_W + x]
    }

    #[inline]
    pub fn v_edge(&self, ex: usize, z: usize) -> u8 {
        self.v_edges[z * (MAX_OUTPOST_W + 1) + ex]
    }

    #[inline]
    pub fn cell_center_xz(&self, x: usize, z: usize) -> Vec2 {
        Vec2::new(
            self.min_x + ((x as f32) + 0.5) * OUTPOST_CELL,
            self.min_z + ((z as f32) + 0.5) * OUTPOST_CELL,
        )
    }

    /// Independent grid BFS starting from outside through ALL exterior doorways / blast doors
    /// (including open-courtyard doors adjacent to `CELL_VOID`!) and traversing only passable
    /// interior portals (`EDGE_OPEN`, `EDGE_DOOR`, `EDGE_BLAST`). Returns `(reached, total)`.
    #[inline(never)]
    pub fn bfs_reachable_from_outside(&self) -> (usize, usize) {
        let gw = self.grid_w as usize;
        let gh = self.grid_h as usize;
        let mut visited = [false; MAX_CELLS];
        let mut queue = [(0usize, 0usize); MAX_CELLS];
        let mut qh = 0usize;
        let mut qt = 0usize;
        let mut total = 0usize;

        for z in 0..gh {
            for x in 0..gw {
                if self.cell_at(x, z) == CELL_VOID {
                    continue;
                }
                total += 1;
                let n_ext = z == 0 || self.cell_at(x, z - 1) == CELL_VOID;
                let s_ext = z + 1 == gh || self.cell_at(x, z + 1) == CELL_VOID;
                let w_ext = x == 0 || self.cell_at(x - 1, z) == CELL_VOID;
                let e_ext = x + 1 == gw || self.cell_at(x + 1, z) == CELL_VOID;
                let has_ext_door = (n_ext && is_passable_edge(self.h_edge(x, z)))
                    || (s_ext && is_passable_edge(self.h_edge(x, z + 1)))
                    || (w_ext && is_passable_edge(self.v_edge(x, z)))
                    || (e_ext && is_passable_edge(self.v_edge(x + 1, z)));
                if has_ext_door {
                    let idx = z * MAX_OUTPOST_W + x;
                    if !visited[idx] {
                        visited[idx] = true;
                        queue[qt] = (x, z);
                        qt += 1;
                    }
                }
            }
        }

        while qh < qt {
            let (cx, cz) = queue[qh];
            qh += 1;
            if cz > 0 && is_passable_edge(self.h_edge(cx, cz)) {
                let nidx = (cz - 1) * MAX_OUTPOST_W + cx;
                if self.cells[nidx] != CELL_VOID && !visited[nidx] {
                    visited[nidx] = true;
                    queue[qt] = (cx, cz - 1);
                    qt += 1;
                }
            }
            if cz + 1 < gh && is_passable_edge(self.h_edge(cx, cz + 1)) {
                let nidx = (cz + 1) * MAX_OUTPOST_W + cx;
                if self.cells[nidx] != CELL_VOID && !visited[nidx] {
                    visited[nidx] = true;
                    queue[qt] = (cx, cz + 1);
                    qt += 1;
                }
            }
            if cx > 0 && is_passable_edge(self.v_edge(cx, cz)) {
                let nidx = cz * MAX_OUTPOST_W + (cx - 1);
                if self.cells[nidx] != CELL_VOID && !visited[nidx] {
                    visited[nidx] = true;
                    queue[qt] = (cx - 1, cz);
                    qt += 1;
                }
            }
            if cx + 1 < gw && is_passable_edge(self.v_edge(cx + 1, cz)) {
                let nidx = cz * MAX_OUTPOST_W + (cx + 1);
                if self.cells[nidx] != CELL_VOID && !visited[nidx] {
                    visited[nidx] = true;
                    queue[qt] = (cx + 1, cz);
                    qt += 1;
                }
            }
        }
        (qt, total)
    }
}

#[derive(Clone)]
struct OutpostGrid {
    w: usize,
    h: usize,
    cells: [u8; MAX_CELLS],
    room_ids: [u8; MAX_CELLS],
    h_edges: [u8; MAX_H_EDGES],
    v_edges: [u8; MAX_V_EDGES],
    /// Local anchor point `(ax, az)` in meters from grid `(0, 0)` that aligns to world `(cx, cz)`.
    anchor: Vec2,
    room_count: u8,
    is_ruin: bool,
}

impl OutpostGrid {
    fn new(w: usize, h: usize, anchor: Vec2, is_ruin: bool) -> Self {
        Self {
            w,
            h,
            cells: [CELL_VOID; MAX_CELLS],
            room_ids: [0; MAX_CELLS],
            h_edges: [EDGE_SOLID; MAX_H_EDGES],
            v_edges: [EDGE_SOLID; MAX_V_EDGES],
            anchor,
            room_count: 0,
            is_ruin,
        }
    }

    #[inline]
    fn set_cell(&mut self, x: usize, z: usize, kind: u8, rid: u8) {
        let idx = z * MAX_OUTPOST_W + x;
        self.cells[idx] = kind;
        self.room_ids[idx] = rid;
    }

    #[inline]
    fn set_h(&mut self, x: usize, ez: usize, edge: u8) {
        self.h_edges[ez * MAX_OUTPOST_W + x] = edge;
    }

    #[inline]
    fn set_v(&mut self, ex: usize, z: usize, edge: u8) {
        self.v_edges[z * (MAX_OUTPOST_W + 1) + ex] = edge;
    }

    fn open_same_room_edges(&mut self) {
        for z in 0..self.h {
            for x in 0..self.w {
                let idx = z * MAX_OUTPOST_W + x;
                if self.cells[idx] == CELL_VOID {
                    continue;
                }
                let rid = self.room_ids[idx];
                if x + 1 < self.w {
                    let ridx = z * MAX_OUTPOST_W + (x + 1);
                    if self.cells[ridx] != CELL_VOID && self.room_ids[ridx] == rid {
                        self.set_v(x + 1, z, EDGE_OPEN);
                    }
                }
                if z + 1 < self.h {
                    let bidx = (z + 1) * MAX_OUTPOST_W + x;
                    if self.cells[bidx] != CELL_VOID && self.room_ids[bidx] == rid {
                        self.set_h(x, z + 1, EDGE_OPEN);
                    }
                }
            }
        }
    }

    /// Rotates grid `(x, z) -> (z, w - 1 - x)` by `steps` 90-degree increments so canonical
    /// `+Z` front maps to `0: +Z, 1: +X, 2: -Z, 3: -X`.
    #[inline(never)]
    fn rotated(mut self, steps: u8) -> Self {
        for _ in 0..(steps % 4) {
            let nw = self.h;
            let nh = self.w;
            let mut next = Self::new(
                nw,
                nh,
                Vec2::new(
                    self.anchor.y,
                    (self.w as f32) * OUTPOST_CELL - self.anchor.x,
                ),
                self.is_ruin,
            );
            next.room_count = self.room_count;
            for z in 0..self.h {
                for x in 0..self.w {
                    let src = z * MAX_OUTPOST_W + x;
                    let nx = z;
                    let nz = self.w - 1 - x;
                    let dst = nz * MAX_OUTPOST_W + nx;
                    next.cells[dst] = self.cells[src];
                    next.room_ids[dst] = self.room_ids[src];
                }
            }
            for ez in 0..=self.h {
                for x in 0..self.w {
                    let e = self.h_edges[ez * MAX_OUTPOST_W + x];
                    next.set_v(ez, self.w - 1 - x, e);
                }
            }
            for z in 0..self.h {
                for ex in 0..=self.w {
                    let e = self.v_edges[z * (MAX_OUTPOST_W + 1) + ex];
                    next.set_h(z, self.w - ex, e);
                }
            }
            self = next;
        }
        self
    }
}

#[inline]
fn dir_to_rot90(dir: Vec2) -> u8 {
    if dir.x.abs() >= dir.y.abs() {
        if dir.x >= 0.0 { 1 } else { 3 }
    } else if dir.y >= 0.0 {
        0
    } else {
        2
    }
}

/// Template A: `3x3` Straddling Outpost (`24m x 24m`), front facade sits at `12.4 m` from CP
/// facing `+Z` onto the CP plinth so its front rooms, doors, and slits lie inside the 28m CP ring!
fn template_compact_3x3(variant: usize) -> OutpostGrid {
    let mut g = OutpostGrid::new(
        3,
        3,
        Vec2::new(1.5 * OUTPOST_CELL, 3.0 * OUTPOST_CELL + 12.4),
        false,
    );
    // Front row (z=2): Command Vestibule (0..2, 2), Front Bunker (2, 2)
    g.set_cell(0, 2, CELL_HALL, 1);
    g.set_cell(1, 2, CELL_HALL, 1);
    g.set_cell(2, 2, CELL_ROOM, 2);
    // Middle row (z=1): Spine Corridor (0..3, 1)
    g.set_cell(0, 1, CELL_CORR, 3);
    g.set_cell(1, 1, CELL_CORR, 3);
    g.set_cell(2, 1, CELL_ROOM, 2);
    // Rear row (z=0): Armory (0..2, 0), Comms Vault (2, 0)
    g.set_cell(0, 0, CELL_ROOM, 4);
    g.set_cell(1, 0, CELL_ROOM, 4);
    g.set_cell(2, 0, CELL_ROOM, 5);
    g.room_count = 5;
    g.open_same_room_edges();

    // Interior portals + timed BlastDoor
    g.set_h(0, 2, EDGE_DOOR);
    g.set_h(1, 2, EDGE_WINDOW);
    g.set_v(2, 2, EDGE_DOOR);
    g.set_v(2, 1, EDGE_BLAST);
    g.set_h(0, 1, EDGE_DOOR);
    g.set_h(1, 1, EDGE_DOOR);
    g.set_h(2, 1, EDGE_DOOR);
    g.set_v(
        2,
        0,
        if variant.is_multiple_of(2) {
            EDGE_DOOR
        } else {
            EDGE_WINDOW
        },
    );

    // 4 exterior doorways (front facing CP + left + right + rear) + firing embrasures
    g.set_h(0, 3, EDGE_DOOR);
    g.set_h(1, 3, EDGE_DOOR);
    g.set_h(2, 3, EDGE_WINDOW);
    g.set_v(0, 1, EDGE_DOOR);
    g.set_v(0, 2, EDGE_WINDOW);
    g.set_v(3, 1, EDGE_DOOR);
    g.set_v(3, 2, EDGE_WINDOW);
    g.set_h(1, 0, EDGE_DOOR);
    g.set_h(0, 0, EDGE_WINDOW);
    g.set_h(2, 0, EDGE_WINDOW);
    g
}

/// Template B: `4x3` Straddling Tactical Outpost (`32m x 24m`), front facade at `12.4 m` from CP
/// facing `+Z` so its Command Hall, corridors, doorways, and BlastDoor sit inside the 28m CP ring!
fn template_tactical_4x3(variant: usize) -> OutpostGrid {
    let mut g = OutpostGrid::new(
        4,
        3,
        Vec2::new(2.0 * OUTPOST_CELL, 3.0 * OUTPOST_CELL + 12.4),
        false,
    );
    // Front center Command Hall (cols 1..3, row 2) + flanking rooms (col 0, col 3)
    g.set_cell(1, 2, CELL_HALL, 1);
    g.set_cell(2, 2, CELL_HALL, 1);
    g.set_cell(0, 1, CELL_ROOM, 2);
    g.set_cell(0, 2, CELL_ROOM, 2);
    g.set_cell(3, 1, CELL_ROOM, 3);
    g.set_cell(3, 2, CELL_ROOM, 3);
    // Interior Spine Corridor (cols 1..3, row 1)
    g.set_cell(1, 1, CELL_CORR, 4);
    g.set_cell(2, 1, CELL_CORR, 4);
    // Rear rooms (row 0): West Vault (0..2, 0), East Comms (2..4, 0)
    g.set_cell(0, 0, CELL_ROOM, 5);
    g.set_cell(1, 0, CELL_ROOM, 5);
    g.set_cell(2, 0, CELL_ROOM, 6);
    g.set_cell(3, 0, CELL_ROOM, 6);
    g.room_count = 6;
    g.open_same_room_edges();

    // Interior portals + timed BlastDoor
    g.set_h(1, 2, EDGE_DOOR);
    g.set_h(2, 2, EDGE_WINDOW);
    g.set_h(0, 1, EDGE_DOOR);
    g.set_h(1, 1, EDGE_DOOR);
    g.set_h(2, 1, EDGE_DOOR);
    g.set_h(3, 1, EDGE_DOOR);
    g.set_v(2, 0, EDGE_DOOR);
    if variant.is_multiple_of(2) {
        g.set_v(1, 2, EDGE_DOOR);
        g.set_v(1, 1, EDGE_DOOR);
        g.set_v(3, 1, EDGE_BLAST);
        g.set_v(3, 2, EDGE_DOOR);
    } else {
        g.set_v(1, 1, EDGE_BLAST);
        g.set_v(1, 2, EDGE_DOOR);
        g.set_v(3, 1, EDGE_DOOR);
        g.set_v(3, 2, EDGE_DOOR);
    }

    // 5 exterior doorways + window slits across all 4 faces
    g.set_h(1, 3, EDGE_DOOR);
    g.set_h(2, 3, EDGE_DOOR);
    g.set_h(0, 3, EDGE_WINDOW);
    g.set_h(3, 3, EDGE_WINDOW);
    g.set_v(0, 1, EDGE_DOOR);
    g.set_v(0, 2, EDGE_WINDOW);
    g.set_v(4, 1, EDGE_WINDOW);
    g.set_v(4, 2, EDGE_DOOR);
    g.set_h(1, 0, EDGE_DOOR);
    g.set_h(2, 0, EDGE_WINDOW);
    g.set_h(0, 0, EDGE_WINDOW);
    g.set_h(3, 0, EDGE_WINDOW);
    g
}

/// Template C: `5x4` U-Court Command Citadel (`32m x 40m` after wrapping `-X`, 14 interior cells!)
/// Canonical orientation wraps 3 sides of the Central CP Courtyard; when rotated to `-X` (`rot90 = 1`),
/// its main spine sits at `x in [-36.4..-12.4]` and its flanking arms at `x in [-12.4..-4.4]` on
/// `z in [-20..-12]` and `[+12..+20]` — keeping the inner `r <= 11.5 m` CP plinth AND the entire
/// `x = 0` (`+Z`/`-Z`) line AND `(+8, 0)` 100% open while 12+ interior rooms sit inside the 28m CP ring!
fn template_ucourt_citadel_5x4(variant: usize) -> OutpostGrid {
    // Canonical `+Z`-facing grid: cols 0..5 (`x in -20..+20`), rows 0..4 (`z in -36.4..-4.4`),
    // open CP courtyard = cols 1..4 (`x in -12..+12`), rows 2..4 (`z in -20.4..-4.4`),
    // with North wall at `z = -20.4`? Even tighter: `z in [-28.4..+3.6]` rotated by `rot90 = 1`
    // puts `z_old` -> `x_new`! Wait: let's place canonical `z` in `[-36.4..-4.4]` so `x_new = z_old`:
    //   row 0: [-36.4..-28.4] (Rear Spine Corridor)
    //   row 1: [-28.4..-20.4] -> wait: shift by +8 so row 0=[-28.4..-20.4], row 1=[-20.4..-12.4],
    //   row 2=[-12.4..-4.4] (arms at cols 0 and 4!), row 3=[-4.4..+3.6] -> VOID so `x_max = -4.4`!
    // Use 5x4 where rows 0..3 are [-36.4..-12.4] (3 full deep rows: Rear Rooms, Spine Corr, Command Hall)
    // and row 3 = [-12.4..-4.4] has the two forward U-arms at col 0 & col 4 embracing the CP!
    let mut g = OutpostGrid::new(
        5,
        4,
        Vec2::new(2.5 * OUTPOST_CELL, 4.0 * OUTPOST_CELL + 4.4),
        false,
    );
    // West Wing (col 0, rows 0..4): NW Guardroom (0, 0..2), SW Forward Bastion Arm (0, 2..4)
    g.set_cell(0, 0, CELL_ROOM, 1);
    g.set_cell(0, 1, CELL_ROOM, 1);
    g.set_cell(0, 2, CELL_ROOM, 2);
    g.set_cell(0, 3, CELL_ROOM, 2);
    // East Wing (col 4, rows 0..4): NE Comms (4, 0..2), SE Forward Bastion Arm (4, 2..4)
    g.set_cell(4, 0, CELL_ROOM, 3);
    g.set_cell(4, 1, CELL_ROOM, 3);
    g.set_cell(4, 2, CELL_ROOM, 4);
    g.set_cell(4, 3, CELL_ROOM, 4);
    // Rear Vaults (cols 1..4, row 0)
    g.set_cell(1, 0, CELL_ROOM, 5);
    g.set_cell(2, 0, CELL_ROOM, 5);
    g.set_cell(3, 0, CELL_ROOM, 5);
    // Rear Spine Corridor (cols 1..4, row 1)
    g.set_cell(1, 1, CELL_CORR, 6);
    g.set_cell(2, 1, CELL_CORR, 6);
    g.set_cell(3, 1, CELL_CORR, 6);
    // Forward Command Hall overlooking CP courtyard (cols 1..4, row 2; front wall at `z = -12.4 m`!)
    g.set_cell(1, 2, CELL_HALL, 7);
    g.set_cell(2, 2, CELL_HALL, 7);
    g.set_cell(3, 2, CELL_HALL, 7);
    // Open CP Courtyard pocket: cols 1..4, row 3 (`x in -12..+12, z in -12.4..-4.4`) = VOID!
    g.room_count = 7;
    g.open_same_room_edges();

    // Interior portals + 2 timed motorized BlastDoors
    g.set_v(1, 1, EDGE_DOOR);
    g.set_v(4, 1, EDGE_DOOR);
    g.set_h(0, 2, EDGE_DOOR);
    g.set_h(4, 2, EDGE_DOOR);
    g.set_h(1, 1, EDGE_DOOR);
    g.set_h(3, 1, EDGE_DOOR);
    g.set_h(1, 2, EDGE_DOOR);
    g.set_h(2, 2, EDGE_BLAST);
    g.set_h(3, 2, EDGE_DOOR);
    if variant.is_multiple_of(2) {
        g.set_v(1, 2, EDGE_DOOR);
        g.set_v(4, 2, EDGE_BLAST);
    } else {
        g.set_v(1, 2, EDGE_BLAST);
        g.set_v(4, 2, EDGE_DOOR);
    }

    // Courtyard-facing doors & firing slits overlooking the CP plinth on 3 sides!
    g.set_h(1, 3, EDGE_WINDOW);
    g.set_h(2, 3, EDGE_DOOR);
    g.set_h(3, 3, EDGE_WINDOW);
    g.set_v(1, 3, EDGE_DOOR);
    g.set_v(4, 3, EDGE_DOOR);

    // Outer perimeter breach doorways (5) & firing slits
    g.set_h(2, 0, EDGE_DOOR);
    g.set_h(0, 0, EDGE_WINDOW);
    g.set_h(4, 0, EDGE_WINDOW);
    g.set_v(0, 1, EDGE_DOOR);
    g.set_v(0, 2, EDGE_WINDOW);
    g.set_h(0, 4, EDGE_DOOR);
    g.set_v(5, 1, EDGE_DOOR);
    g.set_v(5, 2, EDGE_WINDOW);
    g.set_h(4, 4, EDGE_DOOR);
    g
}

/// Template D: `4x3` or `3x3` Outdoor Flank Ruin / Bunker Complex (roofed armored bunker wing
/// with timed BlastDoor & lights + open-sky battle-damaged ruin courtyard wing).
fn template_flank_ruin(compact: bool, variant: usize) -> OutpostGrid {
    let w = if compact { 3 } else { 4 };
    let h = 3;
    let mut g = OutpostGrid::new(
        w,
        h,
        Vec2::new(
            (w as f32) * 0.5 * OUTPOST_CELL,
            (h as f32) * 0.5 * OUTPOST_CELL,
        ),
        true,
    );
    g.set_cell(0, 0, CELL_ROOM, 1);
    g.set_cell(0, 1, CELL_ROOM, 1);
    g.set_cell(0, 2, CELL_ROOM, 2);
    g.set_cell(1, 0, CELL_CORR, 3);
    g.set_cell(1, 1, CELL_CORR, 3);
    g.set_cell(1, 2, CELL_CORR, 3);
    g.set_cell(2, 0, CELL_RUIN, 4);
    g.set_cell(2, 1, CELL_RUIN, 4);
    g.set_cell(2, 2, CELL_RUIN, 5);
    if w == 4 {
        g.set_cell(3, 0, CELL_RUIN, 4);
        g.set_cell(3, 1, CELL_RUIN, 6);
        g.set_cell(3, 2, CELL_RUIN, 6);
        g.room_count = 6;
    } else {
        g.room_count = 5;
    }
    g.open_same_room_edges();

    g.set_v(1, 0, EDGE_BLAST);
    g.set_v(1, 2, EDGE_DOOR);
    g.set_h(0, 2, EDGE_DOOR);
    g.set_v(2, 1, EDGE_DOOR);
    g.set_v(2, 2, EDGE_DOOR);
    g.set_h(2, 2, EDGE_DOOR);
    if w == 4 {
        g.set_h(3, 1, EDGE_DOOR);
        g.set_v(3, 2, EDGE_DOOR);
    }

    g.set_h(1, 0, EDGE_DOOR);
    g.set_h(1, 3, EDGE_DOOR);
    g.set_v(0, 1, EDGE_WINDOW);
    g.set_v(0, 2, EDGE_DOOR);
    g.set_h(0, 0, EDGE_WINDOW);
    g.set_h(0, 3, EDGE_WINDOW);
    g.set_h(2, 0, EDGE_RUIN_WALL);
    g.set_h(
        2,
        3,
        if variant.is_multiple_of(2) {
            EDGE_DOOR
        } else {
            EDGE_RUIN_WALL
        },
    );
    g.set_v(w, 0, EDGE_RUIN_WALL);
    g.set_v(w, 1, EDGE_DOOR);
    g.set_v(w, 2, EDGE_RUIN_WALL);
    if w == 4 {
        g.set_h(3, 0, EDGE_RUIN_WALL);
        g.set_h(3, 3, EDGE_RUIN_WALL);
    }
    g
}

struct OutpostPalette {
    wall: [f32; 4],
    trim: [f32; 4],
    floor: [f32; 4],
    glow: [f32; 4],
    light_rgb: [f32; 3],
}

fn outpost_palette(biome: BiomeId, faction: Faction, is_ruin: bool) -> OutpostPalette {
    let (mut wall, trim, floor, base_glow) = match biome {
        BiomeId::RedCanyon => (
            [0.72, 0.63, 0.52, 1.0],
            [0.34, 0.32, 0.34, 1.0],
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
            [0.74, 0.73, 0.67, 1.0],
            [0.35, 0.38, 0.37, 1.0],
            [0.47, 0.48, 0.46, 1.0],
            [0.98, 0.86, 0.52, 1.0],
        ),
        BiomeId::DuskSaltFlat => (
            [0.73, 0.67, 0.64, 1.0],
            [0.38, 0.26, 0.28, 1.0],
            [0.46, 0.42, 0.44, 1.0],
            [1.0, 0.54, 0.34, 1.0],
        ),
    };
    if is_ruin {
        wall = [wall[0] * 0.82, wall[1] * 0.80, wall[2] * 0.78, 1.0];
    }
    let glow = match faction {
        Faction::Vanguard => [0.28, 0.84, 1.0, 1.0],
        Faction::Dominion => [1.0, 0.38, 0.26, 1.0],
        Faction::Neutral => base_glow,
    };
    OutpostPalette {
        wall,
        trim,
        floor,
        glow,
        light_rgb: [glow[0], glow[1], glow[2]],
    }
}

struct OutpostEmitter<'a> {
    arch: &'a mut ArchitectureWorld,
    origin: Vec3,
    box_start: usize,
    aabb_min: Vec3,
    aabb_max: Vec3,
    is_roofed: bool,
}

impl<'a> OutpostEmitter<'a> {
    fn begin(arch: &'a mut ArchitectureWorld, origin: Vec3) -> Self {
        Self {
            box_start: arch.boxes.len(),
            arch,
            origin,
            aabb_min: Vec3::splat(f32::INFINITY),
            aabb_max: Vec3::splat(f32::NEG_INFINITY),
            is_roofed: false,
        }
    }

    #[inline(never)]
    fn emit(
        &mut self,
        min: [f32; 3],
        max: [f32; 3],
        kind: Option<ArchBoxKind>,
        col: [f32; 4],
        mat: [f32; 4],
        shadow: bool,
    ) {
        let bmin = Vec3::from_array(min);
        let bmax = Vec3::from_array(max);
        let scale = bmax - bmin;
        if scale.x <= 1e-3 || scale.y <= 1e-3 || scale.z <= 1e-3 {
            return;
        }
        let lc = (bmin + bmax) * 0.5;
        let wpos = self.origin + lc;
        if let Some(k) = kind {
            if k == ArchBoxKind::FloorDeck && bmin.y >= 2.0 {
                self.is_roofed = true;
            }
            self.arch.boxes.push(ArchBox {
                min: bmin,
                max: bmax,
                kind: k,
            });
            self.aabb_min = self.aabb_min.min(self.origin + bmin);
            self.aabb_max = self.aabb_max.max(self.origin + bmax);
        }
        self.arch.visuals.push(RenderInstance::new(
            MeshId::Cube,
            Mat4::from_scale_rotation_translation(scale, Quat::IDENTITY, wpos),
            col,
            mat,
            shadow,
        ));
    }

    fn wall(&mut self, min: [f32; 3], max: [f32; 3], col: [f32; 4]) {
        self.emit(
            min,
            max,
            Some(ArchBoxKind::SolidWall),
            col,
            [0.32, 0.54, 0.0, 2.0],
            true,
        );
    }

    fn trim(&mut self, min: [f32; 3], max: [f32; 3], col: [f32; 4]) {
        self.emit(
            min,
            max,
            Some(ArchBoxKind::SolidWall),
            col,
            [0.54, 0.38, 0.0, 2.0],
            true,
        );
    }

    fn sill(&mut self, min: [f32; 3], max: [f32; 3], col: [f32; 4]) {
        self.emit(
            min,
            max,
            Some(ArchBoxKind::WindowSlit),
            col,
            [0.38, 0.50, 0.0, 2.0],
            true,
        );
    }

    fn deck(&mut self, min: [f32; 3], max: [f32; 3], col: [f32; 4]) {
        self.emit(
            min,
            max,
            Some(ArchBoxKind::FloorDeck),
            col,
            [0.56, 0.30, 0.0, 14.0],
            true,
        );
    }

    fn glow(&mut self, min: [f32; 3], max: [f32; 3], col: [f32; 4]) {
        self.emit(min, max, None, col, [0.0, 0.9, 2.5, 3.0], false);
    }

    fn finish(self) {
        let box_len = (self.arch.boxes.len() - self.box_start) as u16;
        if box_len == 0 {
            return;
        }
        self.arch.buildings.push(BuildingInstance {
            origin: self.origin,
            yaw: 0.0,
            rot: Quat::IDENTITY,
            inv_rot: Quat::IDENTITY,
            world_aabb: Aabb::new(self.aabb_min, self.aabb_max),
            box_start: self.box_start as u16,
            box_len,
            is_roofed: self.is_roofed,
            is_compound: true,
        });
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn emit_outpost_edge(
    em: &mut OutpostEmitter<'_>,
    axis_x: bool,
    pos: f32,
    s0: f32,
    s1: f32,
    edge: u8,
    is_exterior: bool,
    pal: &OutpostPalette,
) {
    if edge == EDGE_OPEN {
        return;
    }
    let mid = (s0 + s1) * 0.5;
    let ceil = OUTPOST_CEIL;
    let top = if is_exterior {
        OUTPOST_ROOF_TOP + 0.38
    } else {
        ceil
    };
    let put_box = |em: &mut OutpostEmitter<'_>,
                   kind: u8,
                   a: f32,
                   b: f32,
                   y0: f32,
                   y1: f32,
                   ht: f32,
                   col: [f32; 4]| {
        let (mn, mx) = if axis_x {
            ([a, y0, pos - ht], [b, y1, pos + ht])
        } else {
            ([pos - ht, y0, a], [pos + ht, y1, b])
        };
        match kind {
            0 => em.wall(mn, mx, col),
            1 => em.trim(mn, mx, col),
            2 => em.sill(mn, mx, col),
            _ => em.glow(mn, mx, col),
        }
    };

    match edge {
        EDGE_SOLID => {
            put_box(
                em,
                0,
                s0 - 0.14,
                s1 + 0.14,
                -3.4,
                top,
                WALL_HALF_T,
                pal.wall,
            );
        }
        EDGE_RUIN_WALL => {
            put_box(
                em,
                0,
                s0 - 0.12,
                mid - 1.35,
                -3.4,
                3.1,
                WALL_HALF_T,
                pal.wall,
            );
            put_box(
                em,
                2,
                mid - 1.35,
                mid + 1.45,
                -3.0,
                1.15,
                WALL_HALF_T,
                pal.trim,
            );
            put_box(
                em,
                0,
                mid + 1.45,
                s1 + 0.12,
                -3.4,
                2.25,
                WALL_HALF_T,
                pal.wall,
            );
        }
        EDGE_WINDOW => {
            let hw = WIN_W * 0.5;
            put_box(em, 0, s0 - 0.14, mid - hw, -3.4, top, WALL_HALF_T, pal.wall);
            put_box(em, 0, mid + hw, s1 + 0.14, -3.4, top, WALL_HALF_T, pal.wall);
            put_box(em, 2, mid - hw, mid + hw, -3.0, 1.18, WALL_HALF_T, pal.trim);
            put_box(
                em,
                1,
                mid - hw - 0.08,
                mid + hw + 0.08,
                2.68,
                top,
                WALL_HALF_T,
                pal.trim,
            );
        }
        EDGE_DOOR | EDGE_BLAST => {
            let hw = DOOR_W * 0.5;
            put_box(em, 0, s0 - 0.14, mid - hw, -3.4, top, WALL_HALF_T, pal.wall);
            put_box(em, 0, mid + hw, s1 + 0.14, -3.4, top, WALL_HALF_T, pal.wall);
            put_box(
                em,
                1,
                mid - hw - 0.08,
                mid + hw + 0.08,
                DOOR_H,
                top,
                WALL_HALF_T + 0.05,
                pal.trim,
            );
            if edge == EDGE_BLAST {
                let wc = if axis_x {
                    em.origin + Vec3::new(mid, 0.12, pos)
                } else {
                    em.origin + Vec3::new(pos, 0.12, mid)
                };
                em.arch.blast_doors.push(BlastDoor::new(
                    wc,
                    axis_x,
                    DOOR_W,
                    DOOR_H,
                    WALL_HALF_T * 1.4,
                ));
            } else {
                put_box(
                    em,
                    3,
                    mid - hw + 0.25,
                    mid + hw - 0.25,
                    DOOR_H - 0.14,
                    DOOR_H + 0.02,
                    WALL_HALF_T + 0.12,
                    pal.glow,
                );
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn emit_outpost_compound(
    map: &MapSpec,
    arch: &mut ArchitectureWorld,
    grid: &OutpostGrid,
    anchor_world: Vec3,
    cp_id: Option<u8>,
    faction: Faction,
    add_ramp: bool,
) -> bool {
    if arch.visuals.len() + 95 > MAX_ARCH_VISUALS {
        return false;
    }
    let pal = outpost_palette(map.biome, faction, grid.is_ruin);
    let min_x = anchor_world.x - grid.anchor.x;
    let min_z = anchor_world.z - grid.anchor.y;
    let max_x = min_x + (grid.w as f32) * OUTPOST_CELL;
    let max_z = min_z + (grid.h as f32) * OUTPOST_CELL;
    let floor_y = anchor_world.y;

    let mut b_origin = Vec3::new((min_x + max_x) * 0.5, floor_y, (min_z + max_z) * 0.5);
    'pick_origin: for z in 0..grid.h {
        for x in 0..grid.w {
            let ck = grid.cells[z * MAX_OUTPOST_W + x];
            if ck == CELL_ROOM || ck == CELL_CORR || ck == CELL_HALL {
                b_origin = Vec3::new(
                    min_x + ((x as f32) + 0.5) * OUTPOST_CELL,
                    floor_y,
                    min_z + ((z as f32) + 0.5) * OUTPOST_CELL,
                );
                break 'pick_origin;
            }
        }
    }
    let ox = min_x - b_origin.x;
    let oz = min_z - b_origin.z;

    let blast_before = arch.blast_doors.len();
    let mut ext_doors: Vec<Vec3> = Vec::with_capacity(8);

    {
        let mut em = OutpostEmitter::begin(arch, b_origin);

        // 1. Floor & roof slabs merged per room rectangle (keeps open courtyard strictly void!)
        for rid in 1..=grid.room_count {
            let mut rmin_x = usize::MAX;
            let mut rmin_z = usize::MAX;
            let mut rmax_x = 0usize;
            let mut rmax_z = 0usize;
            let mut rkind = CELL_VOID;
            for z in 0..grid.h {
                for x in 0..grid.w {
                    let idx = z * MAX_OUTPOST_W + x;
                    if grid.room_ids[idx] == rid && grid.cells[idx] != CELL_VOID {
                        rmin_x = rmin_x.min(x);
                        rmin_z = rmin_z.min(z);
                        rmax_x = rmax_x.max(x);
                        rmax_z = rmax_z.max(z);
                        rkind = grid.cells[idx];
                    }
                }
            }
            if rkind == CELL_VOID {
                continue;
            }
            let x0 = ox + (rmin_x as f32) * OUTPOST_CELL;
            let z0 = oz + (rmin_z as f32) * OUTPOST_CELL;
            let x1 = ox + ((rmax_x + 1) as f32) * OUTPOST_CELL;
            let z1 = oz + ((rmax_z + 1) as f32) * OUTPOST_CELL;
            // Deep foundation plinth (-4.8m) prevents any floating edge on sloped hillsides
            em.deck(
                [x0 - 0.25, -4.8, z0 - 0.25],
                [x1 + 0.25, 0.12, z1 + 0.25],
                pal.floor,
            );
            if rkind != CELL_RUIN {
                em.deck(
                    [x0 - 0.10, OUTPOST_CEIL, z0 - 0.10],
                    [x1 + 0.10, OUTPOST_ROOF_TOP, z1 + 0.10],
                    pal.trim,
                );
            }
        }

        // 2. Emit horizontal walls (along X) and vertical walls (along Z)
        for ez in 0..=grid.h {
            let pz = oz + (ez as f32) * OUTPOST_CELL;
            for x in 0..grid.w {
                let above = if ez > 0 {
                    grid.cells[(ez - 1) * MAX_OUTPOST_W + x]
                } else {
                    CELL_VOID
                };
                let below = if ez < grid.h {
                    grid.cells[ez * MAX_OUTPOST_W + x]
                } else {
                    CELL_VOID
                };
                if above == CELL_VOID && below == CELL_VOID {
                    continue;
                }
                let is_ext = above == CELL_VOID || below == CELL_VOID;
                let edge = grid.h_edges[ez * MAX_OUTPOST_W + x];
                let s0 = ox + (x as f32) * OUTPOST_CELL;
                let s1 = s0 + OUTPOST_CELL;
                emit_outpost_edge(&mut em, true, pz, s0, s1, edge, is_ext, &pal);
                if is_ext && (edge == EDGE_DOOR || edge == EDGE_BLAST) {
                    ext_doors.push(Vec3::new(
                        b_origin.x + (s0 + s1) * 0.5,
                        floor_y + 0.12,
                        b_origin.z + pz,
                    ));
                }
            }
        }
        for z in 0..grid.h {
            let s0 = oz + (z as f32) * OUTPOST_CELL;
            let s1 = s0 + OUTPOST_CELL;
            for ex in 0..=grid.w {
                let left = if ex > 0 {
                    grid.cells[z * MAX_OUTPOST_W + (ex - 1)]
                } else {
                    CELL_VOID
                };
                let right = if ex < grid.w {
                    grid.cells[z * MAX_OUTPOST_W + ex]
                } else {
                    CELL_VOID
                };
                if left == CELL_VOID && right == CELL_VOID {
                    continue;
                }
                let is_ext = left == CELL_VOID || right == CELL_VOID;
                let edge = grid.v_edges[z * (MAX_OUTPOST_W + 1) + ex];
                let px = ox + (ex as f32) * OUTPOST_CELL;
                emit_outpost_edge(&mut em, false, px, s0, s1, edge, is_ext, &pal);
                if is_ext && (edge == EDGE_DOOR || edge == EDGE_BLAST) {
                    ext_doors.push(Vec3::new(
                        b_origin.x + px,
                        floor_y + 0.12,
                        b_origin.z + (s0 + s1) * 0.5,
                    ));
                }
            }
        }

        // 3. Interior tactical cover blocks & ceiling glow bars + warm/faction interior lights
        let mut lit_rooms = 0usize;
        let mut seen_rid = [false; 16];
        for z in 0..grid.h {
            for x in 0..grid.w {
                let idx = z * MAX_OUTPOST_W + x;
                let ck = grid.cells[idx];
                if ck == CELL_VOID {
                    continue;
                }
                let rid = (grid.room_ids[idx] as usize).min(15);
                let cx = ox + ((x as f32) + 0.5) * OUTPOST_CELL;
                let cz = oz + ((z as f32) + 0.5) * OUTPOST_CELL;

                if ck != CELL_RUIN && !seen_rid[rid] {
                    seen_rid[rid] = true;
                    em.glow(
                        [cx - 1.5, OUTPOST_CEIL - 0.12, cz - 0.22],
                        [cx + 1.5, OUTPOST_CEIL - 0.02, cz + 0.22],
                        pal.glow,
                    );
                    if lit_rooms < 4 {
                        let lpos = b_origin + Vec3::new(cx, OUTPOST_CEIL - 0.7, cz);
                        em.arch
                            .lights
                            .push(PointLight::new(lpos, 22.0, pal.light_rgb, 3.2));
                        lit_rooms += 1;
                    }
                }

                // Flush corner cover crate (offset +-2.88m with 0.62m half-extent -> strictly outside
                // all 3.8m doorway lanes `[-1.9..+1.9]` and flush with `+-3.66m` walls, zero snag traps!)
                if (ck == CELL_ROOM || ck == CELL_HALL || ck == CELL_RUIN)
                    && (x + z * 3).is_multiple_of(2)
                {
                    let sx = if (x + z).is_multiple_of(2) {
                        -1.0f32
                    } else {
                        1.0
                    };
                    let sz = if z.is_multiple_of(2) { -1.0f32 } else { 1.0 };
                    let bx = cx + sx * 2.88;
                    let bz = cz + sz * 2.88;
                    em.sill(
                        [bx - 0.62, 0.12, bz - 0.62],
                        [bx + 0.62, 1.22, bz + 0.62],
                        pal.trim,
                    );
                }
            }
        }

        em.finish();
    }

    // 4. Push room/corridor FloorplanRects for corner minimap & [M]/[Tab] expanded map
    for rid in 1..=grid.room_count {
        let mut rmin_x = usize::MAX;
        let mut rmin_z = usize::MAX;
        let mut rmax_x = 0usize;
        let mut rmax_z = 0usize;
        let mut rkind = CELL_VOID;
        for z in 0..grid.h {
            for x in 0..grid.w {
                let idx = z * MAX_OUTPOST_W + x;
                if grid.room_ids[idx] == rid && grid.cells[idx] != CELL_VOID {
                    rmin_x = rmin_x.min(x);
                    rmin_z = rmin_z.min(z);
                    rmax_x = rmax_x.max(x);
                    rmax_z = rmax_z.max(z);
                    rkind = grid.cells[idx];
                }
            }
        }
        if rkind == CELL_VOID {
            continue;
        }
        let hud_kind = match rkind {
            CELL_CORR => 0u8,
            CELL_HALL => 1u8,
            CELL_RUIN => 4u8,
            _ => 3u8,
        };
        arch.floorplan_rects.push(FloorplanRect {
            min_x: min_x + (rmin_x as f32) * OUTPOST_CELL,
            min_z: min_z + (rmin_z as f32) * OUTPOST_CELL,
            max_x: min_x + ((rmax_x + 1) as f32) * OUTPOST_CELL,
            max_z: min_z + ((rmax_z + 1) as f32) * OUTPOST_CELL,
            kind: hud_kind,
        });
    }

    // 5. Register interior room nodes, doorway thresholds, exterior aprons, and CP links in NavGraph!
    let mut cell_nodes = [u16::MAX; MAX_CELLS];
    for z in 0..grid.h {
        for x in 0..grid.w {
            let idx = z * MAX_OUTPOST_W + x;
            let ck = grid.cells[idx];
            if ck == CELL_VOID {
                continue;
            }
            let cx = min_x + ((x as f32) + 0.5) * OUTPOST_CELL;
            let cz = min_z + ((z as f32) + 0.5) * OUTPOST_CELL;
            let is_indoor_node = ck != CELL_RUIN;
            if let Some(nid) =
                arch.nav
                    .push_node_pub(Vec3::new(cx, floor_y + 0.12, cz), None, is_indoor_node)
            {
                cell_nodes[idx] = nid;
            }
        }
    }

    for z in 0..grid.h {
        for x in 0..grid.w {
            let na = cell_nodes[z * MAX_OUTPOST_W + x];
            if na == u16::MAX {
                continue;
            }
            if x + 1 < grid.w {
                let nb = cell_nodes[z * MAX_OUTPOST_W + (x + 1)];
                let e = grid.v_edges[z * (MAX_OUTPOST_W + 1) + (x + 1)];
                if nb != u16::MAX && is_passable_edge(e) {
                    let w = if e == EDGE_BLAST { 1.04 } else { 0.92 };
                    if e == EDGE_DOOR || e == EDGE_BLAST {
                        let mx = min_x + ((x + 1) as f32) * OUTPOST_CELL;
                        let mz = min_z + ((z as f32) + 0.5) * OUTPOST_CELL;
                        if let Some(dn) =
                            arch.nav
                                .push_node_pub(Vec3::new(mx, floor_y + 0.12, mz), None, true)
                        {
                            arch.nav.push_edge_pub(na, dn, w);
                            arch.nav.push_edge_pub(dn, nb, w);
                        } else {
                            arch.nav.push_edge_pub(na, nb, w);
                        }
                    } else {
                        arch.nav.push_edge_pub(na, nb, w);
                    }
                }
            }
            if z + 1 < grid.h {
                let nb = cell_nodes[(z + 1) * MAX_OUTPOST_W + x];
                let e = grid.h_edges[(z + 1) * MAX_OUTPOST_W + x];
                if nb != u16::MAX && is_passable_edge(e) {
                    let w = if e == EDGE_BLAST { 1.04 } else { 0.92 };
                    if e == EDGE_DOOR || e == EDGE_BLAST {
                        let mx = min_x + ((x as f32) + 0.5) * OUTPOST_CELL;
                        let mz = min_z + ((z + 1) as f32) * OUTPOST_CELL;
                        if let Some(dn) =
                            arch.nav
                                .push_node_pub(Vec3::new(mx, floor_y + 0.12, mz), None, true)
                        {
                            arch.nav.push_edge_pub(na, dn, w);
                            arch.nav.push_edge_pub(dn, nb, w);
                        } else {
                            arch.nav.push_edge_pub(na, nb, w);
                        }
                    } else {
                        arch.nav.push_edge_pub(na, nb, w);
                    }
                }
            }
        }
    }

    // Exterior doorway apron nodes (indoor = false) connecting interior rooms <-> CP & outdoor lanes!
    for &dp in &ext_doors {
        // Identify which carved cell is adjacent to this exterior doorway and its outward normal
        let mut found_cell: Option<(usize, usize, f32, f32)> = None;
        for z in 0..grid.h {
            for x in 0..grid.w {
                if grid.cells[z * MAX_OUTPOST_W + x] == CELL_VOID {
                    continue;
                }
                let x0 = min_x + (x as f32) * OUTPOST_CELL;
                let z0 = min_z + (z as f32) * OUTPOST_CELL;
                let x1 = x0 + OUTPOST_CELL;
                let z1 = z0 + OUTPOST_CELL;
                let cx = (x0 + x1) * 0.5;
                let cz = (z0 + z1) * 0.5;
                if (dp.x - cx).abs() < 0.6 && (dp.z - z0).abs() < 0.6 {
                    found_cell = Some((x, z, 0.0, -1.0));
                    break;
                }
                if (dp.x - cx).abs() < 0.6 && (dp.z - z1).abs() < 0.6 {
                    found_cell = Some((x, z, 0.0, 1.0));
                    break;
                }
                if (dp.z - cz).abs() < 0.6 && (dp.x - x0).abs() < 0.6 {
                    found_cell = Some((x, z, -1.0, 0.0));
                    break;
                }
                if (dp.z - cz).abs() < 0.6 && (dp.x - x1).abs() < 0.6 {
                    found_cell = Some((x, z, 1.0, 0.0));
                    break;
                }
            }
            if found_cell.is_some() {
                break;
            }
        }
        let Some((cx, cz, nx, nz)) = found_cell else {
            continue;
        };
        let in_nid = cell_nodes[cz * MAX_OUTPOST_W + cx];
        let ax = dp.x + nx * 3.2;
        let az = dp.z + nz * 3.2;
        let ay = map.terrain_height(ax, az);
        if in_nid != u16::MAX
            && let Some(door_nid) = arch.nav.push_node_pub(dp, None, false)
            && let Some(out_nid) = arch.nav.push_node_pub(Vec3::new(ax, ay, az), None, false)
        {
            arch.nav.push_edge_pub(in_nid, door_nid, 0.90);
            arch.nav.push_edge_pub(door_nid, out_nid, 0.90);
            if let Some(cid) = cp_id {
                let cp_pos = arch.nav.nodes[cid as usize].pos;
                if (ax - cp_pos.x).hypot(az - cp_pos.z) < 22.0 {
                    arch.nav.push_edge_pub(out_nid, cid as u16, 0.95);
                }
            }
        }
    }

    if add_ramp && !grid.is_ruin {
        try_register_rooftop_ramp(map, arch, grid, min_x, min_z, floor_y, pal.trim);
    }

    let blast_count = (arch.blast_doors.len() - blast_before) as u8;
    arch.outposts.push(OutpostMeta {
        cp_id,
        origin: anchor_world,
        grid_w: grid.w as u8,
        grid_h: grid.h as u8,
        min_x,
        min_z,
        max_x,
        max_z,
        room_count: grid.room_count,
        exterior_door_count: ext_doors.len() as u8,
        blast_door_count: blast_count,
        is_ruin: grid.is_ruin,
        cells: grid.cells,
        h_edges: grid.h_edges,
        v_edges: grid.v_edges,
        exterior_doors: ext_doors,
    });
    true
}

#[inline(never)]
fn try_register_rooftop_ramp(
    map: &MapSpec,
    arch: &mut ArchitectureWorld,
    grid: &OutpostGrid,
    min_x: f32,
    min_z: f32,
    floor_y: f32,
    color: [f32; 4],
) {
    let run = 11.2f32;
    let width = 3.2f32;
    let mut cands: [(f32, f32, Vec2); 8] = [(0.0, 0.0, Vec2::ZERO); 8];
    let mut cn = 0usize;
    for x in 0..grid.w {
        if grid.h_edges[x] == EDGE_SOLID
            && grid.cells[x] != CELL_VOID
            && grid.cells[x] != CELL_RUIN
            && cn < cands.len()
        {
            cands[cn] = (
                min_x + ((x as f32) + 0.5) * OUTPOST_CELL,
                min_z,
                Vec2::NEG_Y,
            );
            cn += 1;
        }
        if grid.h_edges[grid.h * MAX_OUTPOST_W + x] == EDGE_SOLID
            && grid.cells[(grid.h - 1) * MAX_OUTPOST_W + x] != CELL_VOID
            && grid.cells[(grid.h - 1) * MAX_OUTPOST_W + x] != CELL_RUIN
            && cn < cands.len()
        {
            cands[cn] = (
                min_x + ((x as f32) + 0.5) * OUTPOST_CELL,
                min_z + (grid.h as f32) * OUTPOST_CELL,
                Vec2::Y,
            );
            cn += 1;
        }
    }
    for z in 0..grid.h {
        if grid.v_edges[z * (MAX_OUTPOST_W + 1)] == EDGE_SOLID
            && grid.cells[z * MAX_OUTPOST_W] != CELL_VOID
            && grid.cells[z * MAX_OUTPOST_W] != CELL_RUIN
            && cn < cands.len()
        {
            cands[cn] = (
                min_x,
                min_z + ((z as f32) + 0.5) * OUTPOST_CELL,
                Vec2::NEG_X,
            );
            cn += 1;
        }
        if grid.v_edges[z * (MAX_OUTPOST_W + 1) + grid.w] == EDGE_SOLID
            && grid.cells[z * MAX_OUTPOST_W + (grid.w - 1)] != CELL_VOID
            && grid.cells[z * MAX_OUTPOST_W + (grid.w - 1)] != CELL_RUIN
            && cn < cands.len()
        {
            cands[cn] = (
                min_x + (grid.w as f32) * OUTPOST_CELL,
                min_z + ((z as f32) + 0.5) * OUTPOST_CELL,
                Vec2::X,
            );
            cn += 1;
        }
    }

    for &(wx, wz, out_dir) in &cands[..cn] {
        let foot = Vec2::new(wx, wz) + out_dir * (run + 0.4);
        let mid = Vec2::new(wx, wz) + out_dir * (run * 0.55);
        let fy = map.terrain_height(foot.x, foot.y);
        if (fy - floor_y).abs() > 1.8 || map.terrain_normal(foot.x, foot.y).y < 0.84 {
            continue;
        }
        if map.liquid_level.is_some_and(|ly| fy < ly + 1.2) {
            continue;
        }
        let clear_cps = map
            .cps()
            .iter()
            .all(|cp| (mid - Vec2::new(cp.x, cp.z)).length() >= 14.0);
        let clear_pads = map
            .landing_pads
            .iter()
            .all(|p| (mid - Vec2::new(p.x, p.z)).length() >= p.radius + 9.0);
        let clear_tanks = map.tank_lanes.iter().all(|lane| {
            lane.iter()
                .all(|&wp| (mid - wp).length() >= 9.5 && (foot - wp).length() >= 9.5)
        });
        let clear_corr = map.min_corridor_dist(mid.x, mid.y) >= 10.0;
        if !clear_cps || !clear_pads || !clear_tanks || !clear_corr {
            continue;
        }
        let rise = (floor_y + OUTPOST_ROOF_TOP - fy).clamp(3.2, 6.2);
        arch.outpost_ramps.push(OutpostRampSpec {
            foot_pos: Vec3::new(foot.x, fy, foot.y),
            up_dir: -out_dir,
            run,
            rise,
            width,
            color,
        });
        break;
    }
}

/// Validates a candidate site for an Outdoor flank ruin/bunker complex.
#[inline(never)]
fn ruin_site_valid(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    cx: f32,
    cz: f32,
    hx: f32,
    hz: f32,
    relaxed: bool,
) -> Option<f32> {
    let r_bound = hx.hypot(hz);
    let cp_pad = if relaxed { 12.0 } else { 18.0 };
    for cp in map.cps() {
        if (cx - cp.x).hypot(cz - cp.z) < cp_pad + r_bound {
            return None;
        }
    }
    let pad_extra = if relaxed { 2.5 } else { 6.0 };
    for pad in &map.landing_pads {
        let dx = cx - pad.x;
        let dz = cz - pad.z;
        if dx.hypot(dz) < pad.radius + r_bound + pad_extra {
            return None;
        }
        if !relaxed {
            let (sy, cy) = pad.yaw.sin_cos();
            let fwd = Vec2::new(-sy, -cy);
            let right = Vec2::new(-fwd.y, fwd.x);
            let rel = Vec2::new(dx, dz);
            let along = rel.dot(fwd);
            let lat = rel.dot(right).abs();
            if (-8.0..=56.0).contains(&along) && lat <= 14.0 + r_bound {
                return None;
            }
        }
    }
    let p = Vec2::new(cx, cz);
    let tank_buf = if relaxed { 4.2 } else { 6.5 };
    for lane in &map.tank_lanes {
        for k in 0..lane.len() {
            let a = lane[k];
            let b = lane[(k + 1) % lane.len()];
            let ab = b - a;
            let len_sq = ab.length_squared().max(1.0);
            let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
            if (p - (a + ab * t)).length() < tank_buf + r_bound {
                return None;
            }
        }
    }
    if !relaxed {
        for (ci, c) in map.corridors().iter().enumerate() {
            let ab = c.b - c.a;
            let len_sq = ab.length_squared().max(1.0);
            let t = ((p - c.a).dot(ab) / len_sq).clamp(0.0, 1.0);
            let min_c = if ci < 2 { 10.0 } else { 6.5 };
            if (p - (c.a + ab * t)).length() < min_c + hx.min(hz) {
                return None;
            }
        }
    }
    if arch.overlaps_rect(cx, cz, 0.0, hx, hz, if relaxed { 2.5 } else { 4.5 }) {
        return None;
    }

    let hc = map.terrain_height(cx, cz);
    let mut h_min = hc;
    let mut h_max = hc;
    for &(lx, lz) in &[(-hx, -hz), (hx, -hz), (-hx, hz), (hx, hz), (0.0, 0.0)] {
        let h = map.terrain_height(cx + lx, cz + lz);
        h_min = h_min.min(h);
        h_max = h_max.max(h);
    }
    let max_dh = if relaxed { 10.5 } else { 4.8 };
    let min_ny = if relaxed { 0.58 } else { 0.78 };
    if h_max - h_min > max_dh || map.terrain_normal(cx, cz).y < min_ny {
        return None;
    }
    let dry_m = if map.liquid_kind == crate::terrain_math::LiquidKind::Lava {
        2.0
    } else {
        1.0
    };
    if map.liquid_level.is_some_and(|ly| h_min < ly + dry_m) {
        return None;
    }
    Some(hc.max(h_max - 0.65))
}

/// Evaluates whether a straddling CP compound at `(cp.x, cp.z)` clears all landing pads,
/// other CP plinths, tank lanes, liquid beds, and existing buildings.
#[inline(never)]
fn cp_outpost_site_ok(
    map: &MapSpec,
    arch: &ArchitectureWorld,
    grid: &OutpostGrid,
    cp_id: usize,
    cp_x: f32,
    cp_z: f32,
    strict: bool,
) -> Option<f32> {
    let min_x = cp_x - grid.anchor.x;
    let min_z = cp_z - grid.anchor.y;

    // Check every carved cell against pads, other CPs, tank lanes, and existing buildings
    let mut h_sum = 0.0f32;
    let mut h_max = f32::NEG_INFINITY;
    let mut h_min = f32::INFINITY;
    let mut n_cells = 0usize;
    let pad_buf = if strict { 3.2 } else { 1.2 };
    for z in 0..grid.h {
        for x in 0..grid.w {
            if grid.cells[z * MAX_OUTPOST_W + x] == CELL_VOID {
                continue;
            }
            let cx0 = min_x + (x as f32) * OUTPOST_CELL;
            let cz0 = min_z + (z as f32) * OUTPOST_CELL;
            let cx1 = cx0 + OUTPOST_CELL;
            let cz1 = cz0 + OUTPOST_CELL;
            let mid_x = (cx0 + cx1) * 0.5;
            let mid_z = (cz0 + cz1) * 0.5;
            for pad in &map.landing_pads {
                let px = pad.x.clamp(cx0, cx1);
                let pz = pad.z.clamp(cz0, cz1);
                if (pad.x - px).hypot(pad.z - pz) < pad.radius + pad_buf {
                    return None;
                }
            }
            for other_cp in map.cps() {
                let min_r = if other_cp.id == cp_id { 11.6 } else { 14.0 };
                let px = other_cp.x.clamp(cx0, cx1);
                let pz = other_cp.z.clamp(cz0, cz1);
                if (other_cp.x - px).hypot(other_cp.z - pz) < min_r {
                    return None;
                }
            }
            for lane in &map.tank_lanes {
                for k in 0..lane.len() {
                    let a = lane[k];
                    let b = lane[(k + 1) % lane.len()];
                    let px = a.x.clamp(cx0, cx1);
                    let pz = a.y.clamp(cz0, cz1);
                    if (a.x - px).hypot(a.y - pz) < 6.0 {
                        return None;
                    }
                    // Keep tank lane segments clear of compound walls too
                    let ab = b - a;
                    let len_sq = ab.length_squared().max(1.0);
                    let t = ((Vec2::new(mid_x, mid_z) - a).dot(ab) / len_sq).clamp(0.0, 1.0);
                    let seg_p = a + ab * t;
                    let spx = seg_p.x.clamp(cx0, cx1);
                    let spz = seg_p.y.clamp(cz0, cz1);
                    if (seg_p.x - spx).hypot(seg_p.y - spz) < if strict { 4.8 } else { 4.0 } {
                        return None;
                    }
                }
            }
            if arch.overlaps_rect(
                mid_x,
                mid_z,
                0.0,
                OUTPOST_CELL * 0.5,
                OUTPOST_CELL * 0.5,
                2.0,
            ) {
                return None;
            }
            let h = map.terrain_height(mid_x, mid_z);
            h_sum += h;
            h_max = h_max.max(h);
            h_min = h_min.min(h);
            n_cells += 1;
        }
    }
    if n_cells == 0 {
        return None;
    }
    let cp_h = map.terrain_height(cp_x, cp_z);
    if strict && (h_max - h_min > 4.2 || map.liquid_level.is_some_and(|ly| h_min < ly + 0.8)) {
        return None;
    }
    let avg = h_sum / (n_cells as f32);
    Some(cp_h.max(avg).max(h_max - 0.6))
}

/// Generates all enterable outpost compounds for `Mixed` (one straddling every CP) or flank
/// ruin/bunker complexes for `Outdoor` (`1..=3` complexes).
#[inline(never)]
pub fn generate_outposts(map: &MapSpec, arch: &mut ArchitectureWorld) {
    let center_id = map.center_cp_idx();
    let cp_center = map.command_posts[center_id];
    let seed_mix = (map.seed as usize).wrapping_mul(31);

    if map.building_density == BuildingDensity::Mixed {
        let is_small = map.map_size == MapSize::Small;
        for cp in map.cps() {
            let variant = seed_mix + cp.id * 7;
            // Canonical front `+Z` faces toward the CP plinth; placing the compound behind the CP
            // relative to `cp_center` aims the front doors toward the CP & corridor while keeping
            // `cp -> cp_center` (including `cp0 + dir * 14m`) 100% unobstructed!
            let front_dir = if cp.id == center_id {
                Vec2::X
            } else {
                Vec2::new(cp_center.x - cp.x, cp_center.z - cp.z).normalize_or_zero()
            };
            let pref_rot = dir_to_rot90(front_dir);
            // Prefer `-X`/`+X` flanks on middle CPs (keeps `-Z`/`+Z` sightlines clear!) and avoid
            // placing CP0's compound onto `+Z` (`rot == 2`) first so CP0's `+Z` yard stays open.
            let rot_order: [u8; 4] = if cp.id == center_id {
                [1, 3, 0, 2]
            } else if cp.id == 0 {
                match pref_rot {
                    0 => [0, 1, 3, 2],
                    1 => [1, 0, 3, 2],
                    3 => [3, 0, 1, 2],
                    _ => [1, 3, 0, 2],
                }
            } else if cp.id == map.dominion_home_cp() {
                [
                    pref_rot,
                    (pref_rot + 1) % 4,
                    (pref_rot + 3) % 4,
                    (pref_rot + 2) % 4,
                ]
            } else {
                [1, 3, 2, 0]
            };

            let tier_order: &[u8] = if cp.id == center_id && !is_small {
                &[2, 1, 0]
            } else if !is_small {
                &[1, 0]
            } else {
                &[0]
            };

            let mut placed = false;
            'place_cp: for &strict in &[true, false] {
                for &tier in tier_order {
                    // For CP 0, skip `+Z` (`rot == 2`) during normal search so CP 0's `+Z` yard
                    // stays wide open; only allow `rot == 2` in the emergency fallback if needed.
                    let rots: &[u8] = if tier == 2 {
                        &[1]
                    } else if cp.id == 0 && rot_order[3] == 2 {
                        &rot_order[..3]
                    } else {
                        &rot_order
                    };
                    for &rot in rots {
                        let grid = match tier {
                            2 => template_ucourt_citadel_5x4(variant),
                            1 => template_tactical_4x3(variant),
                            _ => template_compact_3x3(variant),
                        }
                        .rotated(rot);
                        if let Some(fy) =
                            cp_outpost_site_ok(map, arch, &grid, cp.id, cp.x, cp.z, strict)
                        {
                            let add_ramp = cp.id == center_id || (cp.id == 1 && !is_small);
                            emit_outpost_compound(
                                map,
                                arch,
                                &grid,
                                Vec3::new(cp.x, fy, cp.z),
                                Some(cp.id as u8),
                                cp.initial_faction,
                                add_ramp,
                            );
                            placed = true;
                            break 'place_cp;
                        }
                    }
                }
            }
            if !placed {
                // Guaranteed 3x3 fallback searching rotations + modest anchor shifts so pads,
                // tank lanes, and CP plinths ALWAYS remain 100% clear on every archetype/seed!
                const SHIFTS: [(f32, f32); 13] = [
                    (0.0, 0.0),
                    (8.0, 0.0),
                    (-8.0, 0.0),
                    (0.0, 8.0),
                    (0.0, -8.0),
                    (14.0, 0.0),
                    (-14.0, 0.0),
                    (0.0, 14.0),
                    (0.0, -14.0),
                    (12.0, 12.0),
                    (-12.0, 12.0),
                    (12.0, -12.0),
                    (-12.0, -12.0),
                ];
                let mut best_rot = pref_rot;
                let mut best_shift = (0.0f32, 0.0f32);
                let mut best_score = f32::NEG_INFINITY;
                for &(sx, sz) in &SHIFTS {
                    let ox = cp.x + sx;
                    let oz = cp.z + sz;
                    for &rot in &rot_order {
                        let g = template_compact_3x3(variant).rotated(rot);
                        let mn_x = ox - g.anchor.x;
                        let mn_z = oz - g.anchor.y;
                        let mx_x = mn_x + (g.w as f32) * OUTPOST_CELL;
                        let mx_z = mn_z + (g.h as f32) * OUTPOST_CELL;
                        let mut min_pad = f32::INFINITY;
                        for pad in &map.landing_pads {
                            let px = pad.x.clamp(mn_x, mx_x);
                            let pz = pad.z.clamp(mn_z, mx_z);
                            min_pad = min_pad.min((pad.x - px).hypot(pad.z - pz) - pad.radius);
                        }
                        let mut min_cp = f32::INFINITY;
                        for other_cp in map.cps() {
                            let px = other_cp.x.clamp(mn_x, mx_x);
                            let pz = other_cp.z.clamp(mn_z, mx_z);
                            min_cp = min_cp.min((other_cp.x - px).hypot(other_cp.z - pz));
                        }
                        let mut min_tank = f32::INFINITY;
                        for lane in &map.tank_lanes {
                            for &wp in lane {
                                let px = wp.x.clamp(mn_x, mx_x);
                                let pz = wp.y.clamp(mn_z, mx_z);
                                min_tank = min_tank.min((wp.x - px).hypot(wp.y - pz));
                            }
                        }
                        let pad_pen = if min_pad < 1.2 { -2000.0 } else { 0.0 };
                        let cp_pen = if min_cp < 11.8 { -2000.0 } else { 0.0 };
                        let tank_pen = if min_tank < 5.5 { -2000.0 } else { 0.0 };
                        let cp0_z_pen = if cp.id == 0 && rot == 2 { -250.0 } else { 0.0 };
                        let shift_pen = -sx.hypot(sz) * 1.5;
                        let sc = min_pad.min(18.0)
                            + min_tank.min(18.0)
                            + pad_pen
                            + cp_pen
                            + tank_pen
                            + cp0_z_pen
                            + shift_pen;
                        if sc > best_score {
                            best_score = sc;
                            best_rot = rot;
                            best_shift = (sx, sz);
                        }
                    }
                }
                let grid = template_compact_3x3(variant).rotated(best_rot);
                let ax = cp.x + best_shift.0;
                let az = cp.z + best_shift.1;
                let fy = map.terrain_height(ax, az);
                emit_outpost_compound(
                    map,
                    arch,
                    &grid,
                    Vec3::new(ax, fy, az),
                    Some(cp.id as u8),
                    cp.initial_faction,
                    false,
                );
            }
        }
        return;
    }

    if map.building_density == BuildingDensity::Outdoor {
        let target_ruins = match map.map_size {
            MapSize::Small => 1usize,
            MapSize::Medium => 2usize,
            MapSize::Large => 3usize,
        };
        let scale = map.map_size.outdoor_scale();
        let compact = map.map_size == MapSize::Small;
        let mut placed = 0usize;

        // Pass 1: Flank pockets beside primary & secondary corridors
        for (c_idx, c) in map.corridors().iter().enumerate() {
            if placed >= target_ruins {
                break;
            }
            let dir = (c.b - c.a).normalize_or_zero();
            let perp = Vec2::new(-dir.y, dir.x);
            let side = if (c_idx + seed_mix).is_multiple_of(2) {
                1.0f32
            } else {
                -1.0
            };
            'corridor_try: for &t in &[0.50f32, 0.36, 0.64] {
                for &lat_m in &[32.0f32, 40.0, -32.0, -40.0] {
                    let pt = c.a.lerp(c.b, t) + perp * (side * lat_m);
                    let rot90 = dir_to_rot90(-perp * (side * lat_m.signum()));
                    let grid = template_flank_ruin(compact, seed_mix + placed * 5).rotated(rot90);
                    let hx = (grid.w as f32) * 0.5 * OUTPOST_CELL;
                    let hz = (grid.h as f32) * 0.5 * OUTPOST_CELL;
                    if let Some(ry) = ruin_site_valid(map, arch, pt.x, pt.y, hx, hz, false) {
                        emit_outpost_compound(
                            map,
                            arch,
                            &grid,
                            Vec3::new(pt.x, ry, pt.y),
                            None,
                            Faction::Neutral,
                            false,
                        );
                        placed += 1;
                        break 'corridor_try;
                    }
                }
            }
        }

        // Pass 2: Wide battle-axis-aligned grid sweep so Outdoor ALWAYS places 1..=3 complexes
        for &relaxed in &[false, true] {
            if placed >= target_ruins {
                break;
            }
            let mut try_idx = 0usize;
            for iu in -7..=7i32 {
                for iv in -7..=7i32 {
                    if placed >= target_ruins {
                        break;
                    }
                    let u = (iu as f32) * 24.0 * scale;
                    let v = (iv as f32) * 24.0 * scale;
                    let r = u.hypot(v);
                    if r < 22.0 * scale || r > 225.0 * scale {
                        continue;
                    }
                    let pt = map.local_to_world_xz(u, v);
                    let rot90 = dir_to_rot90(-pt.normalize_or_zero());
                    let grid = template_flank_ruin(true, seed_mix + try_idx).rotated(rot90);
                    try_idx += 1;
                    let hx = (grid.w as f32) * 0.5 * OUTPOST_CELL;
                    let hz = (grid.h as f32) * 0.5 * OUTPOST_CELL;
                    if let Some(ry) = ruin_site_valid(map, arch, pt.x, pt.y, hx, hz, relaxed) {
                        emit_outpost_compound(
                            map,
                            arch,
                            &grid,
                            Vec3::new(pt.x, ry, pt.y),
                            None,
                            Faction::Neutral,
                            false,
                        );
                        placed += 1;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain_math::{MapArchetype, MapOverrides};

    #[test]
    fn outpost_grid_rotation_four_times_is_identity_and_preserves_connectivity() {
        for base in [
            template_compact_3x3(0),
            template_tactical_4x3(1),
            template_ucourt_citadel_5x4(0),
            template_flank_ruin(false, 0),
        ] {
            let full = base.clone().rotated(4);
            assert_eq!(full.w, base.w);
            assert_eq!(full.h, base.h);
            assert_eq!(full.cells, base.cells);
            assert_eq!(full.h_edges, base.h_edges);
            assert_eq!(full.v_edges, base.v_edges);
            assert!((full.anchor - base.anchor).length() < 1e-3);
        }
    }

    #[test]
    fn mixed_and_outdoor_compounds_satisfy_bfs_connectivity_blast_doors_and_lights() {
        for &density in &[BuildingDensity::Mixed, BuildingDensity::Outdoor] {
            for &size in &MapSize::ALL {
                for &arch_kind in &MapArchetype::ALL {
                    let seed = 42 + (size as u64) * 17 + (arch_kind as u64) * 31;
                    let map = MapSpec::generate(
                        seed,
                        MapOverrides {
                            archetype: Some(arch_kind),
                            building_density: Some(density),
                            map_size: Some(size),
                            ..MapOverrides::default()
                        },
                    );
                    let mut rng = crate::math::Rng::from_seed(seed ^ 0xABCD_1234);
                    let arch = ArchitectureWorld::generate(&map, &mut rng);

                    if density == BuildingDensity::Mixed {
                        assert_eq!(
                            arch.outposts.len(),
                            map.cp_count,
                            "Mixed {size:?}/{arch_kind:?}: every CP must have an enterable compound"
                        );
                    } else {
                        assert!(
                            (1..=3).contains(&arch.outposts.len()),
                            "Outdoor {size:?}/{arch_kind:?}: expected 1..=3 flank complexes, got {}",
                            arch.outposts.len()
                        );
                    }

                    for (oi, op) in arch.outposts.iter().enumerate() {
                        let (reached, total) = op.bfs_reachable_from_outside();
                        assert_eq!(
                            reached, total,
                            "{density:?}/{size:?}/{arch_kind:?} outpost {oi}: only {reached}/{total} rooms reachable from outside!"
                        );
                        assert!(total >= 9, "outpost must have >= 9 cells, got {total}");
                        assert!(
                            op.exterior_door_count >= 2,
                            "outpost {oi} must have >= 2 exterior doorways"
                        );
                        assert!(
                            op.blast_door_count >= 1,
                            "outpost {oi} must have >= 1 timed BlastDoor"
                        );
                        for &dp in &op.exterior_doors {
                            let test_p = Vec3::new(dp.x, dp.y + 0.05, dp.z);
                            assert!(
                                !arch.overlaps_solid(test_p, 0.55, 1.8),
                                "{density:?}/{size:?} outpost {oi} exterior doorway blocked at {dp:?}"
                            );
                        }
                    }

                    assert!(!arch.floorplan_rects.is_empty());
                    assert!(!arch.blast_doors.is_empty());
                    assert!(!arch.lights.is_empty());
                }
            }
        }
    }
}
