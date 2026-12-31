//! Layout-First Procedural Indoor Base Generator with 6 Distinct Macro-Topologies,
//! Graph-Geodesic 3–9 Command Post Placement, Timed Blast Doors & Launch Hangar Bays (PRD 026).
//!
//! Pipeline:
//! - **Stage 1**: Carve one of 6 genuinely distinct architectural macro-topologies on a `15 × 19`
//!   (`180 m × 228 m`) grid — NO CPs hardcoded yet! Ensures opposite Launch Hangar Bays, timed
//!   motorized Blast Doors, zero dead-end corridor leaves, and 100% BFS graph connectivity.
//! - **Stage 2**: Run BFS graph-geodesic farthest-point sampling across spacious multi-exit rooms
//!   (`area >= 2` cells) to place `3..=9` Command Posts (`A`..`I`), dynamically name each CP from
//!   its chamber role & wing, apply the rolled `OwnershipRegime`, and pick a guaranteed walkable
//!   hero room for the Title preview camera.

use crate::math::{Aabb, Mat4, Quat, Rng, Vec2, Vec3, clamp};
use crate::terrain_math::{
    BiomeId, IndoorLayoutKind, MAX_CPS, MIN_CPS, MapSize, MapSpec, OwnershipRegime,
};
use crate::types::{Faction, FloorplanRect, MeshId, PointLight, RenderInstance};

use super::architecture::{
    ArchBox, ArchBoxKind, ArchitectureWorld, BlastDoor, BuildingInstance, HangarBaySpec,
    MAX_NAV_NODES,
};

pub const MAX_GRID_W: usize = 19;
pub const MAX_GRID_H: usize = 23;
pub const MAX_GRID_CELLS: usize = MAX_GRID_W * MAX_GRID_H;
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
pub enum RoomRole {
    Atrium = 0,
    Hangar = 1,
    Vault = 2,
    Concourse = 3,
    Lab = 4,
    Armory = 5,
    Medbay = 6,
    Security = 7,
    Bunker = 8,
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

pub const MAX_FLOORPLAN_ROOMS: usize = 32;

#[derive(Debug, Clone, Copy)]
pub struct RoomSpec {
    pub id: u8,
    pub kind: CellKind,
    pub role: RoomRole,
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
        role: RoomRole::Vault,
        x0: 0,
        z0: 0,
        w: 0,
        h: 0,
        cp_id: None,
        faction: Faction::Neutral,
    };

    #[inline]
    pub fn center_cell(&self) -> (usize, usize) {
        (self.x0 + self.w / 2, self.z0 + self.h / 2)
    }

    #[inline]
    pub fn center_world_xz(&self, gw: usize, gh: usize) -> Vec2 {
        let c0 = cell_center_xz_dim(self.x0, self.z0, gw, gh);
        let c1 = cell_center_xz_dim(
            self.x0 + self.w.saturating_sub(1),
            self.z0 + self.h.saturating_sub(1),
            gw,
            gh,
        );
        (c0 + c1) * 0.5
    }
}

/// Complete deterministic 2D architectural floorplan generated from `(seed, layout, map_size, cp_count)`.
#[derive(Debug, Clone)]
pub struct Floorplan {
    pub seed: u64,
    pub layout: IndoorLayoutKind,
    pub map_size: MapSize,
    pub grid_w: usize,
    pub grid_h: usize,
    pub ownership_regime: OwnershipRegime,
    pub symmetric: bool,
    pub cells: [CellKind; MAX_GRID_CELLS],
    pub room_ids: [u8; MAX_GRID_CELLS],
    /// Vertical edges between `(x, z)` and `(x+1, z)` for `x in 0..grid_w-1`.
    pub v_edges: [EdgeKind; (MAX_GRID_W - 1) * MAX_GRID_H],
    /// Horizontal edges between `(x, z)` and `(x, z+1)` for `z in 0..grid_h-1`.
    pub h_edges: [EdgeKind; MAX_GRID_W * (MAX_GRID_H - 1)],
    pub rooms: [RoomSpec; MAX_FLOORPLAN_ROOMS],
    pub room_count: usize,
    pub van_hangar_room: usize,
    pub dom_hangar_room: usize,
    pub cp_count: usize,
    pub cp_world_xz: [Vec2; MAX_CPS],
    pub cp_names: [&'static str; MAX_CPS],
    pub cp_factions: [Faction; MAX_CPS],
    pub hero_focus_xz: Vec2,
}

const DIRS: [(isize, isize); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

#[inline(never)]
fn step_cell_dim(x: usize, z: usize, d: usize, gw: usize, gh: usize) -> Option<(usize, usize)> {
    let (dx, dz) = DIRS[d & 3];
    let nx = x as isize + dx;
    let nz = z as isize + dz;
    if nx >= 0 && nx < gw as isize && nz >= 0 && nz < gh as isize {
        Some((nx as usize, nz as usize))
    } else {
        None
    }
}

#[inline]
pub const fn cell_idx(x: usize, z: usize) -> usize {
    z * MAX_GRID_W + x
}

#[inline]
const fn v_edge_idx(x: usize, z: usize) -> usize {
    z * (MAX_GRID_W - 1) + x
}

#[inline]
const fn h_edge_idx(x: usize, z: usize) -> usize {
    z * MAX_GRID_W + x
}

#[inline]
pub fn cell_center_xz_dim(x: usize, z: usize, gw: usize, gh: usize) -> Vec2 {
    Vec2::new(
        (x as f32 - (gw as f32 - 1.0) * 0.5) * CELL_SIZE,
        (z as f32 - (gh as f32 - 1.0) * 0.5) * CELL_SIZE,
    )
}

#[inline]
pub fn cell_min_xz_dim(x: usize, z: usize, gw: usize, gh: usize) -> (f32, f32) {
    let c = cell_center_xz_dim(x, z, gw, gh);
    (c.x - CELL_SIZE * 0.5, c.y - CELL_SIZE * 0.5)
}

#[inline(never)]
fn dynamic_room_cp_name(
    room: &RoomSpec,
    gw: usize,
    gh: usize,
    is_van_hangar: bool,
    is_dom_hangar: bool,
) -> &'static str {
    if is_van_hangar {
        return "VANGUARD HANGAR";
    }
    if is_dom_hangar {
        return "DOMINION HANGAR";
    }
    let c = room.center_world_xz(gw, gh);
    let west = c.x < -14.0;
    let east = c.x > 14.0;
    let north = c.y < -18.0;
    let south = c.y > 18.0;
    match room.role {
        RoomRole::Atrium => {
            if west {
                "WEST ATRIUM"
            } else if east {
                "EAST ATRIUM"
            } else {
                "REACTOR ATRIUM"
            }
        }
        RoomRole::Vault => match (north, south, west, east) {
            (true, _, true, _) => "NORTHWEST VAULT",
            (true, _, _, true) => "NORTHEAST VAULT",
            (_, true, true, _) => "SOUTHWEST VAULT",
            (_, true, _, true) => "SOUTHEAST VAULT",
            (true, _, _, _) => "NORTH VAULT",
            (_, true, _, _) => "SOUTH VAULT",
            _ => "SERVER VAULT",
        },
        RoomRole::Concourse => {
            if west {
                "PORT CONCOURSE"
            } else if east {
                "STARBOARD CONCOURSE"
            } else if north {
                "NORTH CONCOURSE"
            } else if south {
                "SOUTH CONCOURSE"
            } else {
                "CENTRAL CONCOURSE"
            }
        }
        RoomRole::Lab => {
            if west {
                "COOLANT LAB"
            } else if east {
                "SYNTHESIS LAB"
            } else {
                "RESEARCH LAB"
            }
        }
        RoomRole::Armory => {
            if west {
                "PORT ARMORY"
            } else if east {
                "STARBOARD ARMORY"
            } else {
                "CENTRAL ARMORY"
            }
        }
        RoomRole::Medbay => {
            if north {
                "NORTH MEDBAY"
            } else if south {
                "SOUTH MEDBAY"
            } else {
                "SECTOR MEDBAY"
            }
        }
        RoomRole::Security => {
            if north {
                "NORTH SECURITY HUB"
            } else if south {
                "SOUTH SECURITY HUB"
            } else {
                "SECURITY HUB"
            }
        }
        RoomRole::Bunker | RoomRole::Hangar => {
            if west {
                "PORT BASTION"
            } else if east {
                "STARBOARD BAY"
            } else if north {
                "FORWARD BASTION"
            } else {
                "AFT BASTION"
            }
        }
    }
}

impl Floorplan {
    #[inline]
    pub fn rooms(&self) -> &[RoomSpec] {
        &self.rooms[..self.room_count]
    }

    #[inline]
    pub fn cell_center_xz(&self, x: usize, z: usize) -> Vec2 {
        cell_center_xz_dim(x, z, self.grid_w, self.grid_h)
    }

    #[inline]
    pub fn cell_min_xz(&self, x: usize, z: usize) -> (f32, f32) {
        cell_min_xz_dim(x, z, self.grid_w, self.grid_h)
    }

    #[inline]
    fn mirror_xy(&self, x: usize, z: usize) -> (usize, usize) {
        (self.grid_w - 1 - x, self.grid_h - 1 - z)
    }

    #[inline]
    fn step_cell(&self, x: usize, z: usize, d: usize) -> Option<(usize, usize)> {
        step_cell_dim(x, z, d, self.grid_w, self.grid_h)
    }

    #[inline]
    pub fn cell_at(&self, x: usize, z: usize) -> CellKind {
        if x >= self.grid_w || z >= self.grid_h {
            return CellKind::Void;
        }
        self.cells
            .get(cell_idx(x, z))
            .copied()
            .unwrap_or(CellKind::Void)
    }

    #[inline]
    fn rid_at(&self, x: usize, z: usize) -> u8 {
        if x >= self.grid_w || z >= self.grid_h {
            return 0;
        }
        self.room_ids.get(cell_idx(x, z)).copied().unwrap_or(0)
    }

    #[inline]
    fn set_cell(&mut self, x: usize, z: usize, kind: CellKind, rid: u8) {
        if x >= self.grid_w || z >= self.grid_h {
            return;
        }
        let idx = cell_idx(x, z);
        if let Some(c) = self.cells.get_mut(idx) {
            *c = kind;
        }
        if let Some(r) = self.room_ids.get_mut(idx) {
            *r = rid;
        }
    }

    /// Deterministically generates a layout-first floorplan using seed-selected topology & CP count.
    #[inline(never)]
    pub fn generate(seed: u64) -> Self {
        let mut r = Rng::from_seed(seed ^ 0x4D41_505F_4D45_5441);
        let _ = r.range_usize(0, 5);
        let _ = r.range_usize(0, 5);
        let _ = r.range_usize(0, 16);
        let _ = r.range_usize(1, 100);
        let layout = IndoorLayoutKind::ALL[r.range_usize(0, IndoorLayoutKind::ALL.len())];
        let regime = OwnershipRegime::ALL[r.range_usize(0, OwnershipRegime::ALL.len())];
        Self::generate_with_size(seed, layout, MapSize::Medium, None, regime)
    }

    /// Generates a Medium (`15x19`) floorplan for the requested topology & CP override.
    #[inline(never)]
    pub fn generate_with_options(
        seed: u64,
        layout: IndoorLayoutKind,
        cp_count_override: Option<usize>,
        ownership_regime: OwnershipRegime,
    ) -> Self {
        Self::generate_with_size(
            seed,
            layout,
            MapSize::Medium,
            cp_count_override,
            ownership_regime,
        )
    }

    /// Two-stage generator: Stage 1 carves the requested `IndoorLayoutKind` scaled to `map_size`
    /// (`Small: 13x15`, `Medium: 15x19`, `Large: 19x23`), Stage 2 places `3..=9` Command Posts via
    /// graph-geodesic farthest-point sampling.
    #[inline(never)]
    pub fn generate_with_size(
        seed: u64,
        layout: IndoorLayoutKind,
        map_size: MapSize,
        cp_count_override: Option<usize>,
        ownership_regime: OwnershipRegime,
    ) -> Self {
        let (grid_w, grid_h) = map_size.indoor_dims();
        let mut rng = Rng::from_seed(
            seed ^ 0xF100_4B1A_5E26_9911 ^ ((layout as u64) << 40) ^ ((map_size as u64) << 52),
        );
        let symmetric = layout != IndoorLayoutKind::ResearchLabyrinth;
        let mut fp = Self {
            seed,
            layout,
            map_size,
            grid_w,
            grid_h,
            ownership_regime,
            symmetric,
            cells: [CellKind::Void; MAX_GRID_CELLS],
            room_ids: [0; MAX_GRID_CELLS],
            v_edges: [EdgeKind::Solid; (MAX_GRID_W - 1) * MAX_GRID_H],
            h_edges: [EdgeKind::Solid; MAX_GRID_W * (MAX_GRID_H - 1)],
            rooms: [RoomSpec::EMPTY; MAX_FLOORPLAN_ROOMS],
            room_count: 0,
            van_hangar_room: 0,
            dom_hangar_room: 1,
            cp_count: 5,
            cp_world_xz: [Vec2::ZERO; MAX_CPS],
            cp_names: ["SECTOR POST"; MAX_CPS],
            cp_factions: [Faction::Neutral; MAX_CPS],
            hero_focus_xz: Vec2::ZERO,
        };

        // =====================================================================
        // STAGE 1: Architectural Macro-Topology Generation (Zero CPs Hardcoded)
        // =====================================================================
        match layout {
            IndoorLayoutKind::RingComplex => fp.carve_ring_complex(&mut rng),
            IndoorLayoutKind::TwinAtriums => fp.carve_twin_atriums(&mut rng),
            IndoorLayoutKind::ThreeLaneDeck => fp.carve_three_lane_deck(&mut rng),
            IndoorLayoutKind::ResearchLabyrinth => fp.carve_research_labyrinth(&mut rng),
            IndoorLayoutKind::DiagonalStronghold => fp.carve_diagonal_stronghold(&mut rng),
            IndoorLayoutKind::ReactorHub => fp.carve_reactor_hub(&mut rng),
        }

        // Assign doorways, motorized blast doors, and interior firing-slit windows
        fp.assign_portals(&mut rng);
        // Prune stray dead-end corridor cells and guarantee 100% BFS connectivity
        fp.prune_dead_ends();
        fp.ensure_full_connectivity(&mut rng);

        // =====================================================================
        // STAGE 2: Layout-First Geodesic Command Post Placement (3..=9 CPs)
        // =====================================================================
        fp.place_command_posts_on_layout(cp_count_override, ownership_regime, &mut rng);

        fp
    }

    // -------------------------------------------------------------------------
    // Topology 1: RING COMPLEX — Sealed solid hollow center void, double concentric
    // loop concourses, corner vaults & cardinal ring halls scaled to Small/Medium/Large.
    // -------------------------------------------------------------------------
    #[inline(never)]
    fn carve_ring_complex(&mut self, rng: &mut Rng) {
        let (gw, gh) = (self.grid_w, self.grid_h);
        let (cx, cz) = (gw / 2, gh / 2);
        let hx = cx - 1;
        let ix = if gw <= 13 {
            3
        } else if gw <= 15 {
            4
        } else {
            5
        };
        let iz = if gh <= 15 {
            4
        } else if gh <= 19 {
            5
        } else {
            6
        };

        self.add_hangars(hx, hx);
        let corner_z = if gh <= 15 { 2 } else { rng.range_usize(2, 4) };
        self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Vault, 1, corner_z, 2, 2);
        self.try_add_mirrored_room(
            CellKind::WingCommand,
            RoomRole::Vault,
            gw - 3,
            corner_z,
            2,
            2,
        );
        // North & South concourse halls framing outside the central void
        self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Concourse, hx, iz - 1, 3, 2);
        // West & East ring bastions
        self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Bunker, 1, cz - 1, 2, 3);
        // Inner ring flank chambers strictly outside the void
        if gw >= 15 {
            let inner_z = rng.range_usize(iz, iz + 2);
            self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Armory, ix - 1, inner_z, 2, 2);
            self.try_add_mirrored_room(
                CellKind::AuxRoom,
                RoomRole::Security,
                gw - ix - 1,
                iz,
                2,
                2,
            );
        }
        if gw >= 19 {
            // Extra Large outer wing vaults & upper ring bunkers
            self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Lab, 1, 5, 2, 2);
            self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Medbay, gw - 3, 5, 2, 2);
            self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Armory, 4, 3, 2, 2);
            self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Security, gw - 6, 3, 2, 2);
        }

        // Double concentric looping concourse corridors strictly avoiding center void
        self.carve_path((1, 2), (gw - 2, 2), true);
        self.carve_path((1, 2), (1, gh - 3), false);
        self.carve_path((ix, iz), (ix, gh - 1 - iz), false);
        self.carve_path((ix, iz), (gw - 1 - ix, iz), true);
        // Hangar & radial spokes connecting inner & outer rings (never crossing center void!)
        self.carve_path((cx, 2), (cx, iz), false);
        self.carve_path((2, cz), (ix, cz), true);
        self.carve_path((2, iz), (ix, iz), true);
        self.carve_path((gw - 1 - ix, iz), (gw - 3, iz), true);
    }

    // -------------------------------------------------------------------------
    // Topology 2: TWIN ATRIUMS — Two soaring 3x3 atriums (West & East) separated by
    // a central bulkhead spine with 3 parallel blast-door bridge corridors.
    // -------------------------------------------------------------------------
    #[inline(never)]
    fn carve_twin_atriums(&mut self, rng: &mut Rng) {
        let (gw, gh) = (self.grid_w, self.grid_h);
        let (cx, cz) = (gw / 2, gh / 2);
        let hx = cx - 1;
        let ax = if gw <= 13 {
            1
        } else if gw <= 15 {
            2
        } else {
            3
        };
        let az = rng.range_usize(cz - 2, cz + 1);
        let step = if gh <= 15 { 2 } else { 3 };

        self.add_hangars(hx, hx);
        self.try_add_mirrored_room(CellKind::Atrium, RoomRole::Atrium, ax, az, 3, 3);
        // Upper & lower spine security checkpoints (never a central room at cz!)
        let sp_z = if gh <= 15 { 3 } else { 4 };
        self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Security, hx, sp_z, 3, 2);
        // Corner wing rooms
        let corner_z = if gh <= 15 { 2 } else { 3 };
        let east_x = if gw <= 13 { gw - 3 } else { gw - 4 };
        self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Armory, 1, corner_z, 2, 2);
        self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Medbay, east_x, corner_z, 2, 2);
        if gh >= 19 {
            let alt_z = if az >= cz - 1 { 5 } else { cz + 2 };
            self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Lab, 1, alt_z, 2, 2);
        }
        if gw >= 19 {
            // Extra Large mega-complex outer flank bays & forward spine vault
            self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Vault, 1, 6, 2, 3);
            self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Bunker, gw - 3, 6, 2, 3);
            self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Concourse, hx, 6, 3, 2);
        }

        // 3 parallel transverse bridge corridors linking West & East Atriums across central spine
        for &bz in &[cz - step, cz, cz + step] {
            self.carve_path((ax + 2, bz), (gw - 1 - (ax + 2), bz), true);
        }
        // Hangar approaches splitting directly into both West & East Atriums + outer loops
        self.carve_path((hx, 2), (ax + 1, az), true);
        self.carve_path((hx + 2, 2), (gw - ax - 2, gh - az - 3), true);
        self.carve_path((cx, 2), (cx, cz - step), false);
        self.carve_path((1, 4.min(az)), (1, gh - 5), false);
        self.carve_path((ax + 1, sp_z + 1), (hx, sp_z + 1), true);
    }

    // -------------------------------------------------------------------------
    // Topology 3: THREE-LANE DECK — Three parallel armored concourses (Port, Central,
    // Starboard) segmented by transverse blast-door bulkheads across Small/Medium/Large.
    // -------------------------------------------------------------------------
    #[inline(never)]
    fn carve_three_lane_deck(&mut self, rng: &mut Rng) {
        let (gw, gh) = (self.grid_w, self.grid_h);
        let (cx, cz) = (gw / 2, gh / 2);
        let hx = cx - 1;
        let rw = if gw <= 13 { 2 } else { 3 };
        let shift = rng.range_usize(0, 2);

        self.add_hangars(hx, hx);
        let top_z = if gh <= 15 { 3 } else { 4 + shift };
        let alt_top_z = if gh <= 15 { 3 } else { 4 + (1 - shift) };
        // Port & Starboard armored wing chambers (mirrored 180 deg)
        self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Medbay, 1, top_z, rw, 2);
        self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Concourse, 1, cz - 1, rw, 3);
        self.try_add_mirrored_room(
            CellKind::AuxRoom,
            RoomRole::Armory,
            gw - 1 - rw,
            alt_top_z,
            rw,
            2,
        );
        // Central spine bulkhead chambers (segmented, NOT a big open central atrium)
        let sp_z = if gh <= 15 { 4 } else { 5 };
        self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Security, hx, sp_z, 3, 2);
        if gw >= 15 {
            self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Bunker, cx - 2, cz - 1, 2, 3);
        }
        if gh >= 23 {
            self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Vault, 1, 7, 3, 2);
            self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Lab, gw - 4, 7, 3, 2);
            self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Security, hx, 7, 3, 2);
        }

        // 3 parallel N-S armored concourses (Port, Central, Starboard)
        let port_x = 2usize;
        let stbd_x = gw - 3;
        self.carve_path((port_x, 2), (port_x, gh - 3), false);
        self.carve_path((cx, 2), (cx, gh - 3), false);
        // Transverse bulkhead cross-halls connecting all 3 lanes
        if gh <= 15 {
            for &cz_row in &[2usize, cz - 2, cz, cz + 2] {
                self.carve_path((port_x, cz_row), (stbd_x, cz_row), true);
            }
        } else if gh <= 19 {
            for &cz_row in &[2usize, 6, cz, 12] {
                self.carve_path((port_x, cz_row), (stbd_x, cz_row), true);
            }
        } else {
            for &cz_row in &[2usize, 5, 8, cz, 14, 17] {
                self.carve_path((port_x, cz_row), (stbd_x, cz_row), true);
            }
        }
    }

    // -------------------------------------------------------------------------
    // Topology 4: RESEARCH LAB — Seeded asymmetric multi-wing complex with varied
    // irregular chambers & winding cross-halls; NO central hub.
    // -------------------------------------------------------------------------
    #[inline(never)]
    fn carve_research_labyrinth(&mut self, rng: &mut Rng) {
        let (gw, gh) = (self.grid_w, self.grid_h);
        let (cx, cz) = (gw / 2, gh / 2);
        let hx = cx - 1;
        self.add_hangars(hx, hx);

        const ROLES: [RoomRole; 6] = [
            RoomRole::Lab,
            RoomRole::Vault,
            RoomRole::Armory,
            RoomRole::Medbay,
            RoomRole::Security,
            RoomRole::Bunker,
        ];
        let rw = if gw <= 13 { 2 } else { 3 };
        let right_x = gw - rw - 2;
        let bot_z = gh - 5 - usize::from(gh >= 19);
        let anchors: [(usize, usize, usize, usize); 6] = [
            (1 + rng.range_usize(0, 2), 3 + rng.range_usize(0, 2), rw, 2),
            (
                right_x + rng.range_usize(0, 2),
                3 + rng.range_usize(0, 2),
                rw,
                2,
            ),
            (1 + rng.range_usize(0, 2), cz - 1, rw, 3),
            (right_x + rng.range_usize(0, 2), cz - 1, rw, 3),
            (1 + rng.range_usize(0, 2), bot_z, rw, 2),
            (right_x + rng.range_usize(0, 2), bot_z, rw, 2),
        ];
        for (i, &(x0, z0, w, h)) in anchors.iter().enumerate() {
            let kind = if i == 2 || i == 3 {
                CellKind::WingCommand
            } else {
                CellKind::AuxRoom
            };
            if self.can_place_rect(x0, z0, w, h) {
                self.add_room(kind, ROLES[i % ROLES.len()], x0, z0, w, h, Faction::Neutral);
            }
        }
        let target_rooms = match self.map_size {
            MapSize::Small => 10usize,
            MapSize::Medium => 14,
            MapSize::Large => 20,
        };
        for attempt in 0..110usize {
            if self.room_count >= target_rooms {
                break;
            }
            let (w, h) = match rng.range_usize(0, 4) {
                0 => (2, 2),
                1 => (3, 2),
                2 => (2, 3),
                _ => (2, 2),
            };
            if gw <= w + 2 || gh <= h + 6 {
                continue;
            }
            let x0 = rng.range_usize(1, gw - 1 - w);
            let z0 = rng.range_usize(3, gh - 3 - h);
            // Keep center `(cx-1..=cx+1, cz-1..=cz+1)` free of a giant central room
            let hits_center = x0 < cx + 2 && x0 + w > cx - 1 && z0 < cz + 2 && z0 + h > cz - 1;
            if hits_center || !self.can_place_rect(x0, z0, w, h) {
                continue;
            }
            let kind = if w * h >= 6 {
                CellKind::WingCommand
            } else {
                CellKind::AuxRoom
            };
            let role = ROLES[(attempt + self.room_count) % ROLES.len()];
            self.add_room(kind, role, x0, z0, w, h, Faction::Neutral);
        }

        // Connect every room via Prim MST + extra winding loop routes
        let n = self.room_count;
        let mut in_tree = [false; MAX_FLOORPLAN_ROOMS];
        in_tree[0] = true;
        for _ in 1..n {
            let mut best: Option<(usize, usize, usize)> = None;
            for i in 0..n {
                if !in_tree[i] {
                    continue;
                }
                let ci = self.rooms[i].center_cell();
                for (j, &visited) in in_tree.iter().enumerate().take(n) {
                    if visited {
                        continue;
                    }
                    let cj = self.rooms[j].center_cell();
                    let d = ci.0.abs_diff(cj.0) + ci.1.abs_diff(cj.1);
                    if best.is_none_or(|(_, _, bd)| d < bd) {
                        best = Some((i, j, d));
                    }
                }
            }
            if let Some((a, b, _)) = best {
                in_tree[b] = true;
                self.carve_path(
                    self.rooms[a].center_cell(),
                    self.rooms[b].center_cell(),
                    rng.next_bool(0.5),
                );
            }
        }
        // Extra multi-wing loop links so every chamber sits on redundant combat cycles
        for i in 0..n {
            let j = (i + 2 + rng.range_usize(0, 3)) % n;
            if i != j {
                self.carve_path(
                    self.rooms[i].center_cell(),
                    self.rooms[j].center_cell(),
                    rng.next_bool(0.5),
                );
            }
        }
    }

    // -------------------------------------------------------------------------
    // Topology 5: DIAGONAL DECK — Opposite-corner Launch Hangar Bays (NW & SE or
    // NE & SW) linked by diagonal terraced wings, corner bunkers & stepped cross-halls.
    // -------------------------------------------------------------------------
    #[inline(never)]
    fn carve_diagonal_stronghold(&mut self, rng: &mut Rng) {
        let (gw, gh) = (self.grid_w, self.grid_h);
        let (cx, cz) = (gw / 2, gh / 2);
        let flip = rng.next_bool(0.5);
        let fx = |x: usize, w: usize| -> usize { if flip { gw - x - w } else { x } };
        let fp_x = |x: usize| -> usize { if flip { gw - 1 - x } else { x } };

        // Opposite-corner Launch Hangars
        self.add_hangars(fx(1, 3), fx(gw - 4, 3));

        // Opposite off-diagonal Corner Fortresses (NE & SW when hangars are NW & SE)
        let fort_h = if gh <= 15 { 2 } else { 3 };
        self.try_add_mirrored_room(
            CellKind::WingCommand,
            RoomRole::Bunker,
            fx(gw - 5, 3),
            2,
            3,
            fort_h,
        );
        // Diagonal terraced wings marching corner-to-corner
        let step1_z = if gh <= 15 { 4 } else { 5 };
        self.try_add_mirrored_room(
            CellKind::WingCommand,
            RoomRole::Concourse,
            fx(3, 3),
            step1_z,
            3,
            2,
        );
        // Stepped central twin terraces (or central atrium on alternating seeds)
        if rng.next_bool(0.55) {
            self.try_add_mirrored_room(
                CellKind::WingCommand,
                RoomRole::Security,
                fx(cx - 2, 3),
                cz - 2,
                3,
                2,
            );
        } else {
            self.add_room(
                CellKind::Atrium,
                RoomRole::Atrium,
                cx - 1,
                cz - 1,
                3,
                3,
                Faction::Neutral,
            );
        }
        // Upper/lower flanking vaults & outer wing bunkers
        self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Vault, fx(cx - 2, 3), 2, 3, 2);
        self.try_add_mirrored_room(
            CellKind::AuxRoom,
            RoomRole::Armory,
            fx(1, 2),
            cz,
            2,
            if gh <= 15 { 2 } else { 3 },
        );
        self.try_add_mirrored_room(
            CellKind::AuxRoom,
            RoomRole::Lab,
            fx(gw - 4, 2),
            step1_z + 1,
            2,
            2,
        );
        if gw >= 19 {
            self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Vault, fx(6, 3), 5, 3, 2);
            self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Medbay, fx(1, 2), 6, 2, 3);
        }

        // Stepped diagonal spine + perimeter cross-halls
        self.carve_path((fp_x(2), 2), (fp_x(4), step1_z + 1), false);
        self.carve_path((fp_x(4), step1_z + 1), (fp_x(cx), cz), true);
        self.carve_path((fp_x(2), 2), (fp_x(gw - 4), 3), true);
        self.carve_path((fp_x(gw - 4), 3), (fp_x(gw - 3), gh - 3), false);
        self.carve_path((fp_x(1), 2), (fp_x(1), gh - 4), false);
        self.carve_path((fp_x(2), cz + 1), (fp_x(cx), cz), true);
        self.carve_path((fp_x(cx - 1), 3), (fp_x(cx - 1), cz - 2), false);
    }

    // -------------------------------------------------------------------------
    // Topology 6: REACTOR HUB — Classic central-atrium radial hub scaled cleanly.
    // -------------------------------------------------------------------------
    #[inline(never)]
    fn carve_reactor_hub(&mut self, rng: &mut Rng) {
        let (gw, gh) = (self.grid_w, self.grid_h);
        let (cx, cz) = (gw / 2, gh / 2);
        let hx = cx - 1;
        self.add_hangars(hx, hx);
        self.add_room(
            CellKind::Atrium,
            RoomRole::Atrium,
            cx - 1,
            cz - 1,
            3,
            3,
            Faction::Neutral,
        );

        let bx = rng.range_usize(1, (cx - 3).max(2));
        let bz = rng.range_usize(3.max(cz.saturating_sub(5)), cz - 1);
        self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Concourse, bx, bz, 2, 2);

        let aux1_lo = (cx + 2).min(gw - 3);
        let aux1_hi = (gw - 2).max(aux1_lo + 1);
        let aux1_x = rng.range_usize(aux1_lo, aux1_hi);
        let aux1_z = rng.range_usize(3, (cz - 2).max(4));
        self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Armory, aux1_x, aux1_z, 2, 2);

        let sp_z = if gh <= 15 { 3 } else { 4 };
        let (sp_x, sp_w) = match rng.range_usize(0, 3) {
            0 => (hx, 3),
            1 => (cx - 2, 2),
            _ => (cx + 1, 2),
        };
        self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Security, sp_x, sp_z, sp_w, 2);

        let a3_opts: [(usize, usize); 3] = [(1, 1), (2, 1), (gw - 4, cz.saturating_sub(3))];
        let (a3x, a3z) = a3_opts[rng.range_usize(0, a3_opts.len())];
        self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Vault, a3x, a3z, 2, 2);

        if gw >= 19 {
            // Extra Large mega-hub outer cardinal wing vaults
            self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Lab, 1, cz - 1, 2, 3);
            self.try_add_mirrored_room(CellKind::WingCommand, RoomRole::Medbay, gw - 3, 4, 2, 2);
            self.try_add_mirrored_room(CellKind::AuxRoom, RoomRole::Bunker, 4, 3, 2, 2);
        }

        let spine_col = [cx, cx - 1, cx + 1][rng.range_usize(0, 3)];
        let cross_z = (bz + 1).min(cz - 2);
        let routes = [
            ((cx, 2), (spine_col, sp_z + 1), false),
            ((spine_col, sp_z + 1), (cx, cz - 1), true),
            ((hx, 1), (bx, bz), rng.next_bool(0.5)),
            ((bx + 1, bz + 1), (cx - 1, cz), rng.next_bool(0.5)),
            ((hx + 2, 2), (aux1_x, aux1_z), rng.next_bool(0.5)),
            (
                (aux1_x, aux1_z + 1),
                (gw - 2 - bx, gh - 2 - bz),
                rng.next_bool(0.5),
            ),
            ((aux1_x, aux1_z + 1), (cx + 1, cz - 1), true),
            ((bx + 1, cross_z), (cx, cross_z), true),
        ];
        for &(a, b, xf) in &routes {
            self.carve_path(a, b, xf);
        }
        // Stitch all non-hangar upper-half rooms cleanly into the corridor loop
        let n = self.room_count;
        for ri in 0..n {
            let r = self.rooms[ri];
            if r.kind != CellKind::HangarBay && r.kind != CellKind::Atrium && r.z0 < gh / 2 {
                let (ax, az) = r.center_cell();
                self.carve_path((ax, az), (cx, az.clamp(3, cz - 2)), true);
                self.carve_path(
                    (ax, az),
                    if ax < cx - 1 { (bx, bz) } else { (hx + 2, 2) },
                    false,
                );
            }
        }
    }

    fn add_hangars(&mut self, van_x: usize, dom_x: usize) {
        let dom_z = self.grid_h - 3;
        self.van_hangar_room = self.room_count;
        self.add_room(
            CellKind::HangarBay,
            RoomRole::Hangar,
            van_x,
            1,
            3,
            2,
            Faction::Vanguard,
        );
        self.dom_hangar_room = self.room_count;
        self.add_room(
            CellKind::HangarBay,
            RoomRole::Hangar,
            dom_x,
            dom_z,
            3,
            2,
            Faction::Dominion,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn add_room(
        &mut self,
        kind: CellKind,
        role: RoomRole,
        x0: usize,
        z0: usize,
        w: usize,
        h: usize,
        faction: Faction,
    ) -> u8 {
        if self.room_count >= MAX_FLOORPLAN_ROOMS {
            return 0;
        }
        let id = (self.room_count + 1) as u8;
        self.rooms[self.room_count] = RoomSpec {
            id,
            kind,
            role,
            x0,
            z0,
            w,
            h,
            cp_id: None,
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
        if x0 == 0 || z0 == 0 || x0 + w >= self.grid_w || z0 + h >= self.grid_h {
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

    fn try_add_mirrored_room(
        &mut self,
        kind: CellKind,
        role: RoomRole,
        x0: usize,
        z0: usize,
        w: usize,
        h: usize,
    ) -> bool {
        if x0 + w > self.grid_w || z0 + h > self.grid_h {
            return false;
        }
        let mx0 = self.grid_w - x0 - w;
        let mz0 = self.grid_h - z0 - h;
        let self_overlap = x0 < mx0 + w && x0 + w > mx0 && z0 < mz0 + h && z0 + h > mz0;
        if self_overlap
            || !self.can_place_rect(x0, z0, w, h)
            || !self.can_place_rect(mx0, mz0, w, h)
        {
            return false;
        }
        self.add_room(kind, role, x0, z0, w, h, Faction::Neutral);
        self.add_room(kind, role, mx0, mz0, w, h, Faction::Neutral);
        true
    }

    fn carve_cell_corridor(&mut self, x: usize, z: usize) {
        if x == 0 || x >= self.grid_w - 1 || z == 0 || z >= self.grid_h - 1 {
            return;
        }
        if self.cell_at(x, z) == CellKind::Void {
            self.set_cell(x, z, CellKind::Corridor, 0);
        }
        if self.symmetric {
            let (mx, mz) = self.mirror_xy(x, z);
            if self.cell_at(mx, mz) == CellKind::Void {
                self.set_cell(mx, mz, CellKind::Corridor, 0);
            }
        }
    }

    fn carve_path(&mut self, a: (usize, usize), b: (usize, usize), x_first: bool) {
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

    fn set_edge_auto(&mut self, x0: usize, z0: usize, x1: usize, z1: usize, kind: EdgeKind) {
        self.set_edge_raw(x0, z0, x1, z1, kind);
        if self.symmetric {
            let (mx0, mz0) = self.mirror_xy(x0, z0);
            let (mx1, mz1) = self.mirror_xy(x1, z1);
            self.set_edge_raw(mx0, mz0, mx1, mz1, kind);
        }
    }

    #[inline(never)]
    fn assign_portals(&mut self, rng: &mut Rng) {
        let (gw, gh) = (self.grid_w, self.grid_h);
        // 1. Open all internal edges within the same room OR between adjacent corridor cells
        for z in 0..gh {
            for x in 0..gw {
                if self.cell_at(x, z) == CellKind::Void {
                    continue;
                }
                let ra = self.rid_at(x, z);
                for d in [1usize, 3usize] {
                    if let Some((nx, nz)) = self.step_cell(x, z, d)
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
            if self.symmetric && room.kind != CellKind::Atrium && room.z0 >= gh / 2 {
                continue;
            }
            let is_van_h = ri == self.van_hangar_room;
            let is_dom_h = ri == self.dom_hangar_room;
            for side in 0..4usize {
                if (is_van_h && side == 2) || (is_dom_h && side == 3) {
                    continue;
                }
                let mut candidates = [(0usize, 0usize, 0usize, 0usize); 8];
                let mut cand_n = 0usize;
                for z in room.z0..(room.z0 + room.h) {
                    for x in room.x0..(room.x0 + room.w) {
                        if let Some((nx, nz)) = self.step_cell(x, z, side)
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
                    CellKind::WingCommand => side < 2 || rng.next_bool(0.48),
                    _ => rng.next_bool(0.42),
                };
                self.set_edge_auto(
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
                        && rng.next_bool(0.42)
                    {
                        self.set_edge_auto(wx0, wz0, wx1, wz1, EdgeKind::WindowWall);
                    }
                }
            }
        }

        // 3. Place strategic corridor security Blast Doors along straight hallways & transverse bridges
        let mut corridor_doors = 0usize;
        let max_corridor_doors = match self.map_size {
            MapSize::Small => 3usize,
            MapSize::Medium => 4,
            MapSize::Large => 6,
        };
        if self.layout == IndoorLayoutKind::TwinAtriums {
            let (cx, cz) = (gw / 2, gh / 2);
            let step = if gh <= 15 { 2 } else { 3 };
            for &bz in &[cz - step, cz, cz + step] {
                if self.cell_at(cx - 1, bz) == CellKind::Corridor
                    && self.cell_at(cx, bz) == CellKind::Corridor
                {
                    self.set_edge_auto(cx - 1, bz, cx, bz, EdgeKind::BlastDoor);
                    corridor_doors += 1;
                }
            }
        }
        let z_end = if self.symmetric { gh / 2 - 1 } else { gh - 2 };
        for z in 3..z_end {
            for x in 1..(gw - 1) {
                if corridor_doors >= max_corridor_doors {
                    break;
                }
                if self.cell_at(x, z) == CellKind::Corridor
                    && self.cell_at(x, z + 1) == CellKind::Corridor
                    && self.edge_between(x, z, x, z + 1) == EdgeKind::Open
                    && self.cell_at(x - 1, z) == CellKind::Void
                    && self.cell_at(x + 1, z) == CellKind::Void
                    && rng.next_bool(0.50)
                {
                    self.set_edge_auto(x, z, x, z + 1, EdgeKind::BlastDoor);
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
            if let Some((nx, nz)) = self.step_cell(x, z, d)
                && self.edge_between(x, z, nx, nz).is_passable()
            {
                deg += 1;
            }
        }
        deg
    }

    #[inline(never)]
    fn prune_dead_ends(&mut self) {
        let (gw, gh) = (self.grid_w, self.grid_h);
        for _ in 0..36 {
            let mut changed = false;
            for z in 1..(gh - 1) {
                for x in 1..(gw - 1) {
                    if self.cell_at(x, z) != CellKind::Corridor
                        || self.cell_passable_degree(x, z) > 1
                    {
                        continue;
                    }
                    let mut linked = false;
                    for d in 0..4 {
                        if let Some((nx, nz)) = self.step_cell(x, z, d)
                            && self.cell_at(nx, nz) != CellKind::Void
                            && !self.edge_between(x, z, nx, nz).is_passable()
                        {
                            let ek = if self.rid_at(nx, nz) > 0 {
                                EdgeKind::Archway
                            } else {
                                EdgeKind::Open
                            };
                            self.set_edge_auto(x, z, nx, nz, ek);
                            linked = true;
                            changed = true;
                            break;
                        }
                    }
                    if !linked {
                        let pairs: [(usize, usize); 2] = [(x, z), self.mirror_xy(x, z)];
                        let count = if self.symmetric { 2 } else { 1 };
                        for &(cx, cz) in &pairs[..count] {
                            if self.cell_at(cx, cz) == CellKind::Corridor {
                                self.set_cell(cx, cz, CellKind::Void, 0);
                                for d in 0..4 {
                                    if let Some((nx, nz)) = self.step_cell(cx, cz, d) {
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

    /// Runs BFS from Vanguard Hangar and opens any blocked boundary edges until 100% of carved
    /// cells are reachable and every room has `>= 2` distinct doorway exits.
    #[inline(never)]
    fn ensure_full_connectivity(&mut self, rng: &mut Rng) {
        let (gw, gh) = (self.grid_w, self.grid_h);
        let n_rooms = self.room_count;
        for ri in 0..n_rooms {
            let room = self.rooms[ri];
            if self.symmetric && room.z0 >= gh / 2 && room.kind != CellKind::Atrium {
                continue;
            }
            'fill: for z in room.z0..(room.z0 + room.h) {
                for x in room.x0..(room.x0 + room.w) {
                    if self.count_room_exits(&room) >= 2 {
                        break 'fill;
                    }
                    for d in 0..4 {
                        if let Some((nx, nz)) = self.step_cell(x, z, d)
                            && self.cell_at(nx, nz) != CellKind::Void
                            && self.rid_at(nx, nz) != room.id
                            && !self.edge_between(x, z, nx, nz).is_passable()
                        {
                            let dk = if rng.next_bool(0.5) {
                                EdgeKind::BlastDoor
                            } else {
                                EdgeKind::Archway
                            };
                            self.set_edge_auto(x, z, nx, nz, dk);
                            if self.count_room_exits(&room) >= 2 {
                                break 'fill;
                            }
                        }
                    }
                }
            }
            // If the room still has < 2 exits (only touched 1 carved neighbor), carve a second
            // corridor from another perimeter Void neighbor to the nearest carved cell outside.
            if self.count_room_exits(&room) < 2 {
                let mut launch = None;
                'find_void: for z in room.z0..(room.z0 + room.h) {
                    for x in room.x0..(room.x0 + room.w) {
                        for d in 0..4 {
                            if let Some((nx, nz)) = self.step_cell(x, z, d)
                                && nx > 0
                                && nx < gw - 1
                                && nz > 0
                                && nz < gh - 1
                                && self.cell_at(nx, nz) == CellKind::Void
                            {
                                launch = Some((x, z, nx, nz));
                                break 'find_void;
                            }
                        }
                    }
                }
                if let Some((rx, rz, nx, nz)) = launch {
                    let mut best = None;
                    let mut best_d = usize::MAX;
                    for z in 1..(gh - 1) {
                        for x in 1..(gw - 1) {
                            if self.cell_at(x, z) != CellKind::Void && self.rid_at(x, z) != room.id
                            {
                                let dist = x.abs_diff(nx) + z.abs_diff(nz);
                                if dist < best_d {
                                    best_d = dist;
                                    best = Some((x, z));
                                }
                            }
                        }
                    }
                    if let Some((tx, tz)) = best {
                        self.carve_path((nx, nz), (tx, tz), true);
                        self.set_edge_auto(rx, rz, nx, nz, EdgeKind::Archway);
                        for z in 1..(gh - 1) {
                            for x in 1..(gw - 1) {
                                if self.cell_at(x, z) != CellKind::Void {
                                    for d in [1usize, 3] {
                                        if let Some((ax, az)) = self.step_cell(x, z, d)
                                            && self.cell_at(ax, az) != CellKind::Void
                                            && !self.edge_between(x, z, ax, az).is_passable()
                                            && (self.rid_at(x, z) == 0 || self.rid_at(ax, az) == 0)
                                        {
                                            let ek = if self.rid_at(x, z) == 0
                                                && self.rid_at(ax, az) == 0
                                            {
                                                EdgeKind::Open
                                            } else {
                                                EdgeKind::Archway
                                            };
                                            self.set_edge_auto(x, z, ax, az, ek);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let (sx, sz) = self.rooms[self.van_hangar_room].center_cell();
        for _ in 0..28 {
            let visited = self.bfs_from(sx, sz);
            let mut bridged = false;
            'outer: for z in 1..(gh - 1) {
                for x in 1..(gw - 1) {
                    if self.cell_at(x, z) == CellKind::Void || visited[cell_idx(x, z)] {
                        continue;
                    }
                    for d in 0..4 {
                        if let Some((nx, nz)) = self.step_cell(x, z, d)
                            && visited[cell_idx(nx, nz)]
                        {
                            let ek = if self.rid_at(x, z) == 0 && self.rid_at(nx, nz) == 0 {
                                EdgeKind::Open
                            } else {
                                EdgeKind::Archway
                            };
                            self.set_edge_auto(x, z, nx, nz, ek);
                            bridged = true;
                            break 'outer;
                        }
                    }
                }
            }
            if !bridged {
                // If an isolated component has a Void gap between it and visited cells, carve a link
                let mut unvis_cell = None;
                let mut vis_cell = None;
                for z in 1..(gh - 1) {
                    for x in 1..(gw - 1) {
                        if self.cell_at(x, z) != CellKind::Void && !visited[cell_idx(x, z)] {
                            unvis_cell = Some((x, z));
                            break;
                        }
                    }
                    if unvis_cell.is_some() {
                        break;
                    }
                }
                if let Some((ux, uz)) = unvis_cell {
                    let mut best_d = usize::MAX;
                    for z in 1..(gh - 1) {
                        for x in 1..(gw - 1) {
                            if visited[cell_idx(x, z)] {
                                let d = x.abs_diff(ux) + z.abs_diff(uz);
                                if d < best_d {
                                    best_d = d;
                                    vis_cell = Some((x, z));
                                }
                            }
                        }
                    }
                    if let Some((vx, vz)) = vis_cell {
                        self.carve_path((ux, uz), (vx, vz), true);
                        for z in 1..(gh - 1) {
                            for x in 1..(gw - 1) {
                                if self.cell_at(x, z) != CellKind::Void {
                                    for d in [1usize, 3] {
                                        if let Some((nx, nz)) = self.step_cell(x, z, d)
                                            && self.cell_at(nx, nz) != CellKind::Void
                                            && !self.edge_between(x, z, nx, nz).is_passable()
                                            && (self.rid_at(x, z) == 0 || self.rid_at(nx, nz) == 0)
                                        {
                                            let ek = if self.rid_at(x, z) == 0
                                                && self.rid_at(nx, nz) == 0
                                            {
                                                EdgeKind::Open
                                            } else {
                                                EdgeKind::Archway
                                            };
                                            self.set_edge_auto(x, z, nx, nz, ek);
                                        }
                                    }
                                }
                            }
                        }
                        continue;
                    }
                }
                break;
            }
        }
    }

    // -------------------------------------------------------------------------
    // STAGE 2: Layout-First Geodesic Command Post Placement (3..=9 CPs)
    // -------------------------------------------------------------------------
    #[inline(never)]
    fn place_command_posts_on_layout(
        &mut self,
        cp_count_override: Option<usize>,
        ownership_regime: OwnershipRegime,
        rng: &mut Rng,
    ) {
        let (gw, gh) = (self.grid_w, self.grid_h);
        // Collect all spacious non-hangar rooms (`area >= 2`) as CP candidates
        let mut cand_rooms = [0usize; MAX_FLOORPLAN_ROOMS];
        let mut cand_n = 0usize;
        for (ri, r) in self.rooms.iter().copied().enumerate().take(self.room_count) {
            if r.kind != CellKind::HangarBay && r.w * r.h >= 2 && cand_n < cand_rooms.len() {
                cand_rooms[cand_n] = ri;
                cand_n += 1;
            }
        }

        let max_room_cps = (2 + cand_n).clamp(MIN_CPS, MAX_CPS);
        let cp_count = match cp_count_override {
            Some(req) => req.clamp(MIN_CPS, max_room_cps),
            None => {
                let (lo_sz, hi_sz) = self.map_size.default_cp_range();
                let lo = lo_sz.min(max_room_cps);
                let hi = hi_sz.min(max_room_cps);
                rng.range_usize(lo, hi + 1)
            }
        };
        self.cp_count = cp_count;

        // Precompute geodesic BFS distance grids from Vanguard & Dominion Hangars
        let van_c = self.rooms[self.van_hangar_room].center_cell();
        let dom_c = self.rooms[self.dom_hangar_room].center_cell();
        let dist_from_van = self.bfs_dist_from(van_c.0, van_c.1);
        let dist_from_dom = self.bfs_dist_from(dom_c.0, dom_c.1);

        let mut selected_rooms = [0usize; MAX_CPS];
        selected_rooms[0] = self.van_hangar_room;
        selected_rooms[1] = self.dom_hangar_room;
        let mut sel_n = 2usize;

        let mut min_geo = [u16::MAX; MAX_GRID_CELLS];
        for i in 0..MAX_GRID_CELLS {
            min_geo[i] = dist_from_van[i].min(dist_from_dom[i]);
        }

        let mut quad_counts = [0usize; 4];
        for &ri in &selected_rooms[..sel_n] {
            let c = self.rooms[ri].center_world_xz(gw, gh);
            let q = usize::from(c.x >= 0.0) + usize::from(c.y >= 0.0) * 2;
            quad_counts[q] += 1;
        }

        while sel_n < cp_count {
            let mut best_ri = usize::MAX;
            let mut best_score = f32::NEG_INFINITY;
            for &ri in &cand_rooms[..cand_n] {
                if selected_rooms[..sel_n].contains(&ri) {
                    continue;
                }
                let r = self.rooms[ri];
                let (cx, cz) = r.center_cell();
                let geo = min_geo[cell_idx(cx, cz)];
                if geo == u16::MAX {
                    continue;
                }
                let wpos = r.center_world_xz(gw, gh);
                let mut min_euclid = f32::INFINITY;
                for &sri in &selected_rooms[..sel_n] {
                    min_euclid =
                        min_euclid.min((wpos - self.rooms[sri].center_world_xz(gw, gh)).length());
                }
                let q = usize::from(wpos.x >= 0.0) + usize::from(wpos.y >= 0.0) * 2;
                let min_q = quad_counts.iter().copied().min().unwrap_or(0);
                let quad_bonus = if quad_counts[q] == min_q { 2.4 } else { 0.0 };
                let size_bonus = match r.kind {
                    CellKind::Atrium => 1.5,
                    CellKind::WingCommand => 0.75,
                    _ => {
                        if r.w * r.h >= 6 {
                            0.55
                        } else {
                            0.2
                        }
                    }
                };
                let exits_bonus = (self.count_room_exits(&r).min(4) as f32) * 0.25;
                let jitter = rng.range_f32(-0.35, 0.35);
                let score = (geo as f32)
                    + (min_euclid / CELL_SIZE) * 0.18
                    + quad_bonus
                    + size_bonus
                    + exits_bonus
                    + jitter;
                if score > best_score {
                    best_score = score;
                    best_ri = ri;
                }
            }
            if best_ri == usize::MAX {
                break;
            }
            selected_rooms[sel_n] = best_ri;
            sel_n += 1;
            let r = self.rooms[best_ri];
            let wpos = r.center_world_xz(gw, gh);
            let q = usize::from(wpos.x >= 0.0) + usize::from(wpos.y >= 0.0) * 2;
            quad_counts[q] += 1;
            let (rcx, rcz) = r.center_cell();
            let dgrid = self.bfs_dist_from(rcx, rcz);
            for i in 0..MAX_GRID_CELLS {
                if dgrid[i] < min_geo[i] {
                    min_geo[i] = dgrid[i];
                }
            }
        }
        self.cp_count = sel_n;

        // Order selected rooms: 0 = Vanguard Hangar, last = Dominion Hangar, interior sorted by
        // geodesic bias `(dist_from_van - dist_from_dom)` so A..I progress Vanguard -> Dominion!
        let mut ordered = [0usize; MAX_CPS];
        ordered[0] = self.van_hangar_room;
        ordered[self.cp_count - 1] = self.dom_hangar_room;
        let mid_n = self.cp_count.saturating_sub(2);
        let mut mids = [0usize; MAX_CPS];
        mids[..mid_n].copy_from_slice(&selected_rooms[2..self.cp_count]);
        let room_bias = |ri: usize| -> (i32, i32) {
            let (cx, cz) = self.rooms[ri].center_cell();
            let dv = dist_from_van[cell_idx(cx, cz)] as i32;
            let dd = dist_from_dom[cell_idx(cx, cz)] as i32;
            (dv - dd, cx as i32)
        };
        for i in 1..mid_n {
            let key = mids[i];
            let kb = room_bias(key);
            let mut j = i;
            while j > 0 && room_bias(mids[j - 1]) > kb {
                mids[j] = mids[j - 1];
                j -= 1;
            }
            mids[j] = key;
        }
        ordered[1..(1 + mid_n)].copy_from_slice(&mids[..mid_n]);

        ownership_regime.assign(self.cp_count, rng, &mut self.cp_factions);

        for (cp_id, &ri) in ordered.iter().enumerate().take(self.cp_count) {
            let is_van_h = ri == self.van_hangar_room;
            let is_dom_h = ri == self.dom_hangar_room;
            let fac = self.cp_factions[cp_id];
            self.rooms[ri].cp_id = Some(cp_id as u8);
            self.rooms[ri].faction = fac;
            let room = self.rooms[ri];
            let mut pos = room.center_world_xz(gw, gh);
            if is_van_h {
                pos.y += 6.0;
            } else if is_dom_h {
                pos.y -= 6.0;
            }
            self.cp_world_xz[cp_id] = pos;
            self.cp_names[cp_id] = dynamic_room_cp_name(&room, gw, gh, is_van_h, is_dom_h);
        }

        let mut best_hero = ordered[1.min(self.cp_count - 1)];
        let mut best_hero_score = -1i32;
        for (ri, r) in self.rooms.iter().copied().enumerate().take(self.room_count) {
            if r.kind == CellKind::HangarBay {
                continue;
            }
            let score = (r.w * r.h) as i32 * 4
                + if r.kind == CellKind::Atrium { 30 } else { 0 }
                + if r.cp_id.is_some() { 8 } else { 0 };
            if score > best_hero_score {
                best_hero_score = score;
                best_hero = ri;
            }
        }
        self.hero_focus_xz = self.rooms[best_hero].center_world_xz(gw, gh);
    }

    #[inline(never)]
    pub fn count_room_exits(&self, room: &RoomSpec) -> usize {
        let mut count = 0usize;
        for z in room.z0..(room.z0 + room.h) {
            for x in room.x0..(room.x0 + room.w) {
                for d in 0..4 {
                    if let Some((nx, nz)) = self.step_cell(x, z, d)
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
    pub fn bfs_dist_from(&self, sx: usize, sz: usize) -> [u16; MAX_GRID_CELLS] {
        let mut dist = [u16::MAX; MAX_GRID_CELLS];
        let mut queue = [(0usize, 0usize); MAX_GRID_CELLS];
        let mut head = 0usize;
        let mut tail = 0usize;
        if self.cell_at(sx, sz) == CellKind::Void {
            return dist;
        }
        dist[cell_idx(sx, sz)] = 0;
        queue[tail] = (sx, sz);
        tail += 1;
        while head < tail {
            let (x, z) = queue[head];
            head += 1;
            let cur_d = dist[cell_idx(x, z)].saturating_add(1);
            for d in 0..4 {
                if let Some((nx, nz)) = self.step_cell(x, z, d) {
                    let nidx = cell_idx(nx, nz);
                    if dist[nidx] == u16::MAX
                        && self.cell_at(nx, nz) != CellKind::Void
                        && self.edge_between(x, z, nx, nz).is_passable()
                    {
                        dist[nidx] = cur_d;
                        queue[tail] = (nx, nz);
                        tail += 1;
                    }
                }
            }
        }
        dist
    }

    #[inline(never)]
    pub fn bfs_from(&self, sx: usize, sz: usize) -> [bool; MAX_GRID_CELLS] {
        let dist = self.bfs_dist_from(sx, sz);
        let mut vis = [false; MAX_GRID_CELLS];
        for i in 0..MAX_GRID_CELLS {
            vis[i] = dist[i] != u16::MAX;
        }
        vis
    }

    /// Returns a compact fingerprint of carved cells + doorways for determinism/variety tests.
    pub fn layout_signature(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        h ^= (self.grid_w as u64) << 8 | (self.grid_h as u64);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        for z in 0..self.grid_h {
            for x in 0..self.grid_w {
                h ^= self.cell_at(x, z) as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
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

struct ChunkEmitter<'a> {
    arch: &'a mut ArchitectureWorld,
    box_start: usize,
    aabb_min: Vec3,
    aabb_max: Vec3,
    is_roofed: bool,
}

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
            [0.38, 0.48, 0.0, 2.0],
            [0.62, 0.32, 0.0, 2.0],
            [0.44, 0.44, 0.0, 2.0],
            [0.58, 0.28, 0.0, 14.0],
            [0.60, 0.34, 0.0, 2.0],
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
    fn emit_rel(&mut self, style: u8, cx: f32, cz: f32, z_sign: f32, b: [f32; 6], col: &[f32; 4]) {
        let za = cz + b[2] * z_sign;
        let zb = cz + b[5] * z_sign;
        self.emit(
            style,
            [cx + b[0], b[1], za.min(zb)],
            [cx + b[3], b[4], za.max(zb)],
            col,
        );
    }

    #[inline(never)]
    fn emit_table(
        &mut self,
        cx: f32,
        cz: f32,
        z_sign: f32,
        items: &[(u8, u8, [i16; 6])],
        cols: &[&[f32; 4]],
    ) {
        for &(style, ci, cm) in items {
            let b = [
                cm[0] as f32 * 0.01,
                cm[1] as f32 * 0.01,
                cm[2] as f32 * 0.01,
                cm[3] as f32 * 0.01,
                cm[4] as f32 * 0.01,
                cm[5] as f32 * 0.01,
            ];
            self.emit_rel(style, cx, cz, z_sign, b, cols[ci as usize]);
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
            is_compound: false,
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

/// Emits a complete, airtight, lit, NavGraph-routed `ArchitectureWorld` from `map`.
#[inline(never)]
pub fn build_indoor_base(map: &MapSpec) -> ArchitectureWorld {
    let fp = Floorplan::generate_with_size(
        map.seed,
        map.indoor_layout,
        map.map_size,
        Some(map.cp_count),
        map.ownership_regime,
    );
    let (gw, gh) = (fp.grid_w, fp.grid_h);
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
        if gz <= gh / 3 {
            VAN_GLOW
        } else if gz >= (gh * 2) / 3 {
            DOM_GLOW
        } else {
            pal.accent
        }
    };

    const ATRIUM_STATIC: [(u8, u8, [i16; 6]); 26] = [
        (S_TRIM, 0, [-1645, 0, -1645, -1435, 1350, -1435]),
        (S_TRIM, 0, [1435, 0, -1645, 1645, 1350, -1435]),
        (S_TRIM, 0, [-1645, 0, 1435, -1435, 1350, 1645]),
        (S_TRIM, 0, [1435, 0, 1435, 1645, 1350, 1645]),
        (S_GLOW, 1, [-1438, 100, -1562, -1426, 1230, -1518]),
        (S_GLOW, 1, [1426, 100, -1562, 1438, 1230, -1518]),
        (S_GLOW, 1, [-1438, 100, 1518, -1426, 1230, 1562]),
        (S_GLOW, 1, [1426, 100, 1518, 1438, 1230, 1562]),
        (S_DTRIM, 0, [-1750, 1265, -1095, 1750, 1350, -1005]),
        (S_DTRIM, 0, [-1750, 1265, -395, 1750, 1350, -305]),
        (S_DTRIM, 0, [-1750, 1265, 305, 1750, 1350, 395]),
        (S_DTRIM, 0, [-1750, 1265, 1005, 1750, 1350, 1095]),
        (S_DTRIM, 0, [-1095, 1280, -1750, -1005, 1350, 1750]),
        (S_DTRIM, 0, [1005, 1280, -1750, 1095, 1350, 1750]),
        (S_GLOW, 1, [-860, 1334, -260, -340, 1348, 260]),
        (S_GLOW, 1, [340, 1334, -260, 860, 1348, 260]),
        (S_GLOW, 1, [-260, 1334, -860, 260, 1348, -340]),
        (S_GLOW, 1, [-260, 1334, 340, 260, 1348, 860]),
        (S_SILL, 0, [-1100, 0, -615, -740, 124, -505]),
        (S_SILL, 0, [740, 0, 505, 1100, 124, 615]),
        (S_SILL, 0, [-615, 0, 740, -505, 124, 1100]),
        (S_SILL, 0, [505, 0, -1100, 615, 124, -740]),
        (S_GLOW, 2, [-18, 13, -1750, 18, 18, -750]),
        (S_GLOW, 3, [-18, 13, 750, 18, 18, 1750]),
        (S_GLOW, 1, [-1750, 13, -18, -750, 18, 18]),
        (S_GLOW, 1, [750, 13, -18, 1750, 18, 18]),
    ];
    const HANGAR_STATIC: [(u8, u8, [i16; 6]); 13] = [
        (S_TRIM, 0, [-1830, -120, 1140, -1300, 1572, 1260]),
        (S_TRIM, 0, [1300, -120, 1140, 1830, 1572, 1260]),
        (S_TRIM, 0, [-1300, 1250, 1140, 1300, 1572, 1260]),
        (S_GLOW, 1, [-1280, 1218, 1134, 1280, 1246, 1266]),
        (S_SHIELD, 4, [-1300, 0, 1165, 1300, 1250, 1235]),
        (S_DTRIM, 0, [-1240, 1425, -1150, -1160, 1500, 1150]),
        (S_DTRIM, 0, [-440, 1425, -1150, -360, 1500, 1150]),
        (S_DTRIM, 0, [360, 1425, -1150, 440, 1500, 1150]),
        (S_DTRIM, 0, [1160, 1425, -1150, 1240, 1500, 1150]),
        (S_GLOW, 1, [-596, 13, -1100, -564, 18, 1100]),
        (S_GLOW, 1, [564, 13, -1100, 596, 18, 1100]),
        (S_SILL, 0, [-1480, 0, -220, -1160, 122, 220]),
        (S_SILL, 0, [1160, 0, -220, 1480, 122, 220]),
    ];
    const WING_STATIC: [(u8, u8, [i16; 6]); 4] = [
        (S_DTRIM, 0, [-1150, 895, -35, 1150, 960, 35]),
        (S_GLOW, 1, [-420, 944, -28, 420, 958, 28]),
        (S_SILL, 0, [-170, 0, -565, 170, 122, -455]),
        (S_SILL, 0, [-170, 0, 455, 170, 122, 565]),
    ];

    for (ri, room) in fp.rooms().iter().enumerate() {
        let (x0, z0) = fp.cell_min_xz(room.x0, room.z0);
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
        let cols: [&[f32; 4]; 5] = [&pal.trim, &r_glow, &VAN_GLOW, &DOM_GLOW, &ZERO_COL];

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
            CellKind::Atrium => em.emit_table(cx, cz, 1.0, &ATRIUM_STATIC, &cols),
            CellKind::HangarBay => {
                let is_van = ri == fp.van_hangar_room;
                let z_sign = if is_van { -1.0 } else { 1.0 };
                let mouth_z = cz + z_sign * 12.0;
                em.emit_table(cx, cz, z_sign, &HANGAR_STATIC, &cols);
                em.arch.hangar_bays[usize::from(!is_van)] = Some(HangarBaySpec {
                    faction: room.faction,
                    min: Vec3::new(x0, BASE_FLOOR_Y, z0),
                    max: Vec3::new(x1, BASE_FLOOR_Y + ceil, z1),
                    mouth_center: Vec3::new(cx, BASE_FLOOR_Y + HANGAR_MOUTH_H * 0.5, mouth_z),
                    mouth_half_w: HANGAR_MOUTH_HALF_W,
                    mouth_half_h: HANGAR_MOUTH_H * 0.5,
                    launch_dir: Vec3::new(0.0, 0.0, z_sign),
                    ship_spawn: Vec3::new(cx, BASE_FLOOR_Y + 2.4, mouth_z - z_sign * 7.4),
                });
            }
            CellKind::WingCommand => {
                if room.w >= 2 && room.h >= 2 {
                    em.emit_table(cx, cz, 1.0, &WING_STATIC, &cols);
                }
                if room.w >= 3 || room.h >= 3 {
                    // Add architectural accent corner pillars for larger wing vaults/fortresses
                    let px = (room.w as f32 * CELL_SIZE * 0.5) - 2.6;
                    let pz = (room.h as f32 * CELL_SIZE * 0.5) - 2.6;
                    for &(sx, sz) in &[(-1.0f32, -1.0f32), (1.0, 1.0)] {
                        em.emit_rel(
                            S_TRIM,
                            cx,
                            cz,
                            1.0,
                            [
                                sx * px - 0.75,
                                0.0,
                                sz * pz - 0.75,
                                sx * px + 0.75,
                                ceil,
                                sz * pz + 0.75,
                            ],
                            &pal.trim,
                        );
                    }
                }
            }
            CellKind::AuxRoom => {
                em.emit_rel(
                    S_GLOW,
                    cx,
                    cz,
                    1.0,
                    [-2.6, ceil - 0.16, -0.24, 2.6, ceil - 0.02, 0.24],
                    &r_glow,
                );
                if room.cp_id.is_none() && room.w == 2 && room.h == 2 && rng.next_bool(0.45) {
                    em.emit_rel(
                        S_TRIM,
                        cx,
                        cz,
                        1.0,
                        [-1.4, 0.0, -1.4, 1.4, ceil, 1.4],
                        &pal.trim,
                    );
                } else if room.w >= 3 && room.h >= 2 {
                    for &ox in &[-5.2f32, 5.2] {
                        em.emit_rel(
                            S_SILL,
                            cx,
                            cz,
                            1.0,
                            [ox - 1.1, 0.0, -4.4, ox + 1.1, 1.22, -3.2],
                            &pal.trim,
                        );
                    }
                } else if room.w >= 2 && room.h >= 2 && room.cp_id.is_none() {
                    em.emit_rel(
                        S_SILL,
                        cx,
                        cz,
                        1.0,
                        [-2.0, 0.0, -4.6, 2.0, 1.22, -3.6],
                        &pal.trim,
                    );
                }
            }
            CellKind::Corridor | CellKind::Void => {}
        }
        em.finish();

        if arch.lights.len() < 30 {
            match room.kind {
                CellKind::Atrium => {
                    push_room_light(&mut arch, cx, ceil - 2.2, cz, 42.0, pal.light_rgb, 5.2);
                    for &o in &[-10.5f32, 10.5] {
                        if arch.lights.len() < 30 {
                            push_room_light(
                                &mut arch,
                                cx + o,
                                6.5,
                                cz + o,
                                26.0,
                                pal.light_rgb,
                                3.2,
                            );
                        }
                    }
                }
                CellKind::HangarBay => {
                    for &ox in &[-8.5f32, 8.5] {
                        if arch.lights.len() < 30 {
                            push_room_light(&mut arch, cx + ox, 9.2, cz, 34.0, r_light_rgb, 4.2);
                        }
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
    }

    // 2. Merge Corridor Cells into Horizontal Runs
    for z in 1..(gh - 1) {
        let mut x = 1usize;
        while x < gw - 1 {
            if fp.cell_at(x, z) != CellKind::Corridor {
                x += 1;
                continue;
            }
            let x_start = x;
            while x + 1 < gw - 1 && fp.cell_at(x + 1, z) == CellKind::Corridor {
                x += 1;
            }
            let x_end = x;
            let (rx0, rz0) = fp.cell_min_xz(x_start, z);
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
                let cc = fp.cell_center_xz(gx, z);
                em.emit(
                    S_DTRIM,
                    [cc.x - 0.28, CEIL_CORRIDOR - 0.52, rz0 + 0.3],
                    [cc.x + 0.28, CEIL_CORRIDOR, rz1 - 0.3],
                    &pal.trim,
                );
            }
            em.finish();

            if arch.lights.len() < 32 && (x_end > x_start || z % 3 == 0) {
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

    // 3. Emit Airtight Perimeter Walls, Partition Walls, Archways, Blast Doors & Windows
    let van_h = fp.rooms[fp.van_hangar_room];
    let dom_h = fp.rooms[fp.dom_hangar_room];
    for quad in 0..4usize {
        let mut em = ChunkEmitter::begin(&mut arch);
        for axis_i in 0..2u8 {
            let axis_x = axis_i != 0;
            let z_lim = gh + usize::from(axis_x);
            let x_lim = gw + usize::from(!axis_x);
            for z in 0..z_lim {
                for x in 0..x_lim {
                    let a = if axis_x {
                        if z > 0 {
                            fp.cell_at(x, z - 1)
                        } else {
                            CellKind::Void
                        }
                    } else if x > 0 {
                        fp.cell_at(x - 1, z)
                    } else {
                        CellKind::Void
                    };
                    let b = if (axis_x && z < gh) || (!axis_x && x < gw) {
                        fp.cell_at(x, z)
                    } else {
                        CellKind::Void
                    };
                    if a == CellKind::Void && b == CellKind::Void {
                        continue;
                    }
                    // Leave exterior Launch Bay Mouths wide open for BOTH Hangars (any X position!)
                    let is_van_mouth = axis_x
                        && z == van_h.z0
                        && x >= van_h.x0
                        && x < van_h.x0 + van_h.w
                        && b == CellKind::HangarBay;
                    let is_dom_mouth = axis_x
                        && z == dom_h.z0 + dom_h.h
                        && x >= dom_h.x0
                        && x < dom_h.x0 + dom_h.w
                        && a == CellKind::HangarBay;
                    if is_van_mouth || is_dom_mouth {
                        continue;
                    }
                    let edge = if a != CellKind::Void && b != CellKind::Void {
                        if axis_x {
                            fp.edge_between(x, z - 1, x, z)
                        } else {
                            fp.edge_between(x - 1, z, x, z)
                        }
                    } else {
                        EdgeKind::Solid
                    };
                    if edge == EdgeKind::Open {
                        continue;
                    }
                    let (gx0, gz0) = fp.cell_min_xz(x.min(gw - 1), z.min(gh - 1));
                    let (pos, span0, qx, qz) = if axis_x {
                        let bz = if z < gh { gz0 } else { gz0 + CELL_SIZE };
                        (bz, gx0, gx0 + CELL_SIZE * 0.5, bz)
                    } else {
                        let bx = if x < gw { gx0 } else { gx0 + CELL_SIZE };
                        (bx, gz0, bx, gz0 + CELL_SIZE * 0.5)
                    };
                    if usize::from(qx >= 0.0) + usize::from(qz >= 0.0) * 2 != quad {
                        continue;
                    }
                    emit_wall_edge(
                        &mut em,
                        axis_x,
                        pos,
                        span0,
                        span0 + CELL_SIZE,
                        a.ceiling_height().max(b.ceiling_height()),
                        edge,
                        &pal,
                        zone_glow(z.min(gh - 1)),
                    );
                }
            }
        }
        em.finish();
    }

    // 4. Build Exact Room-to-Room & Doorway-Centered NavGraph (nodes 0..cp_count = CPs)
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
    if edge == EdgeKind::Solid {
        put(
            S_WALL,
            span0 - 0.15,
            span1 + 0.15,
            -1.2,
            top,
            WALL_HALF_T,
            &pal.wall,
        );
        return;
    }
    if edge == EdgeKind::Open {
        return;
    }
    let is_win = edge == EdgeKind::WindowWall;
    let hw = if is_win { 3.4 } else { DOOR_CLEAR_W * 0.5 };
    let lintel_y = if is_win { 3.15 } else { DOOR_CLEAR_H };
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
        lintel_y,
        top,
        WALL_HALF_T + if is_win { 0.0 } else { 0.06 },
        &pal.trim,
    );
    match edge {
        EdgeKind::BlastDoor => {
            let wc = if axis_x {
                Vec3::new(mid, BASE_FLOOR_Y, pos)
            } else {
                Vec3::new(pos, BASE_FLOOR_Y, mid)
            };
            em.arch.blast_doors.push(BlastDoor::new(
                wc,
                axis_x,
                DOOR_CLEAR_W,
                DOOR_CLEAR_H,
                WALL_HALF_T * 1.45,
            ));
        }
        EdgeKind::Archway => put(
            S_GLOW,
            mid - hw + 0.25,
            mid + hw - 0.25,
            DOOR_CLEAR_H - 0.18,
            DOOR_CLEAR_H + 0.02,
            WALL_HALF_T + 0.14,
            &glow,
        ),
        EdgeKind::WindowWall => put(
            S_SILL,
            mid - hw,
            mid + hw,
            0.0,
            1.18,
            WALL_HALF_T,
            &pal.trim,
        ),
        _ => {}
    }
}

#[inline(never)]
fn build_indoor_navgraph(fp: &Floorplan, arch: &mut ArchitectureWorld) {
    let (gw, gh) = (fp.grid_w, fp.grid_h);
    // Nodes 0..cp_count: exact Command Post centers
    for (cp_id, &xz) in fp.cp_world_xz.iter().enumerate().take(fp.cp_count) {
        arch.nav.push_node_pub(
            Vec3::new(xz.x, BASE_FLOOR_Y + 0.12, xz.y),
            Some(cp_id as u8),
            true,
        );
    }

    let van_h = fp.rooms[fp.van_hangar_room];
    let dom_h = fp.rooms[fp.dom_hangar_room];
    let van_ship_cell = (van_h.x0 + 1, van_h.z0);
    let dom_ship_cell = (dom_h.x0 + 1, dom_h.z0 + dom_h.h - 1);

    let mut cell_node = [u16::MAX; MAX_GRID_CELLS];
    for z in 1..(gh - 1) {
        for x in 1..(gw - 1) {
            let idx = cell_idx(x, z);
            if fp.cells[idx] == CellKind::Void || (x, z) == van_ship_cell || (x, z) == dom_ship_cell
            {
                continue;
            }
            let c = fp.cell_center_xz(x, z);
            let pos = Vec3::new(c.x, BASE_FLOOR_Y + 0.12, c.y);
            if let Some(nid) = arch.nav.push_node_pub(pos, None, true) {
                cell_node[idx] = nid;
            }
        }
    }

    // Link each CP node only to unobstructed cells inside its CP room (guaranteed zero cover-pinning!)
    for room in fp.rooms() {
        if let Some(cp_id) = room.cp_id {
            let cp_pos = arch.nav.nodes[cp_id as usize].pos;
            let orig = Vec3::new(cp_pos.x, BASE_FLOOR_Y + 0.68, cp_pos.z);
            let mut linked_any = false;
            let mut nearest_nid = u16::MAX;
            let mut nearest_d2 = f32::INFINITY;
            for z in room.z0..(room.z0 + room.h) {
                for x in room.x0..(room.x0 + room.w) {
                    let nid = cell_node[cell_idx(x, z)];
                    if nid == u16::MAX {
                        continue;
                    }
                    let npos = arch.nav.nodes[nid as usize].pos;
                    let delta = Vec3::new(npos.x - orig.x, 0.0, npos.z - orig.z);
                    let d2 = delta.length_squared();
                    if d2 < nearest_d2 {
                        nearest_d2 = d2;
                        nearest_nid = nid;
                    }
                    let dist = d2.sqrt();
                    let clear = dist <= 0.8
                        || arch
                            .raycast_padded(orig, delta / dist, (dist - 0.15).max(0.0), 0.58, true)
                            .is_none();
                    if clear {
                        arch.nav.push_edge_pub(cp_id as u16, nid, 1.0);
                        linked_any = true;
                    }
                }
            }
            if !linked_any && nearest_nid != u16::MAX {
                arch.nav.push_edge_pub(cp_id as u16, nearest_nid, 1.0);
            }
        }
    }

    for z in 1..(gh - 1) {
        for x in 1..(gw - 1) {
            let na = cell_node[cell_idx(x, z)];
            if na == u16::MAX {
                continue;
            }
            for d in [1usize, 3usize] {
                if let Some((nx, nz)) = fp.step_cell(x, z, d) {
                    let nb = cell_node[cell_idx(nx, nz)];
                    let edge = fp.edge_between(x, z, nx, nz);
                    if nb == u16::MAX || !edge.is_passable() {
                        continue;
                    }
                    if edge.is_door() && arch.nav.nodes.len() < MAX_NAV_NODES {
                        let mid = (fp.cell_center_xz(x, z) + fp.cell_center_xz(nx, nz)) * 0.5;
                        if let Some(d_nid) = arch.nav.push_node_pub(
                            Vec3::new(mid.x, BASE_FLOOR_Y + 0.12, mid.y),
                            None,
                            true,
                        ) {
                            let w = if edge == EdgeKind::BlastDoor {
                                1.08
                            } else {
                                1.0
                            };
                            arch.nav.push_edge_pub(na, d_nid, w);
                            arch.nav.push_edge_pub(d_nid, nb, w);
                            continue;
                        }
                    }
                    arch.nav.push_edge_pub(na, nb, 1.0);
                }
            }
        }
    }

    arch.nav.build_routing_tables();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain_math::{BuildingDensity, MapOverrides};

    #[test]
    fn all_six_indoor_topologies_scale_across_small_medium_large_with_full_connectivity() {
        for map_size in MapSize::ALL {
            let (exp_w, exp_h) = map_size.indoor_dims();
            let mut sigs = Vec::new();
            let test_cps = match map_size {
                MapSize::Small => 5,
                MapSize::Medium => 7,
                MapSize::Large => 9,
            };
            for layout in IndoorLayoutKind::ALL {
                let fp = Floorplan::generate_with_size(
                    42,
                    layout,
                    map_size,
                    Some(test_cps),
                    OwnershipRegime::FrontierScramble,
                );
                assert_eq!(fp.layout, layout);
                assert_eq!(fp.map_size, map_size);
                assert_eq!((fp.grid_w, fp.grid_h), (exp_w, exp_h));
                assert_eq!(fp.cp_count, test_cps);
                sigs.push(fp.layout_signature());

                // RingComplex MUST have solid void at grid center (gw/2, gh/2) on ALL sizes!
                if layout == IndoorLayoutKind::RingComplex {
                    assert_eq!(
                        fp.cell_at(exp_w / 2, exp_h / 2),
                        CellKind::Void,
                        "RingComplex ({map_size:?}) must have NO walkable floor cell at grid center"
                    );
                }

                // 100% BFS connectivity from Vanguard Hangar
                let (sx, sz) = fp.rooms[fp.van_hangar_room].center_cell();
                let vis = fp.bfs_from(sx, sz);
                for z in 0..exp_h {
                    for x in 0..exp_w {
                        if fp.cell_at(x, z) != CellKind::Void {
                            assert!(
                                vis[cell_idx(x, z)],
                                "{layout:?}/{map_size:?}: carved cell ({x},{z}) unreachable"
                            );
                        }
                    }
                }

                // Every CP room has >= 2 exits and area >= 2
                let mut cp_rooms_found = 0usize;
                for room in fp.rooms() {
                    if room.cp_id.is_some() {
                        cp_rooms_found += 1;
                        assert!(
                            room.w * room.h >= 2,
                            "{layout:?}/{map_size:?}: CP room must have area >= 2"
                        );
                        assert!(
                            fp.count_room_exits(room) >= 2,
                            "{layout:?}/{map_size:?}: CP room {:?} has < 2 exits",
                            room.cp_id
                        );
                    }
                }
                assert_eq!(cp_rooms_found, test_cps);

                // Build full indoor ArchitectureWorld and verify NavGraph, Hero focus, Hangars, BlastDoors
                let map = MapSpec::generate(
                    42,
                    MapOverrides {
                        building_density: Some(BuildingDensity::Indoor),
                        map_size: Some(map_size),
                        indoor_layout: Some(layout),
                        cp_count: Some(test_cps),
                        ..MapOverrides::default()
                    },
                );
                assert!(map.is_indoor());
                let arch = build_indoor_base(&map);
                assert!(arch.is_indoor_base);
                assert!(
                    arch.ground_floor_y(map.hero_focus_xz.x, map.hero_focus_xz.y)
                        .is_some(),
                    "{layout:?}/{map_size:?}: hero_focus_xz must lie on a walkable interior floor"
                );
                assert!(
                    arch.visuals.len() <= 2400,
                    "{layout:?}/{map_size:?}: visuals {} exceeded budget",
                    arch.visuals.len()
                );
                assert!(arch.hangar_bays[0].is_some() && arch.hangar_bays[1].is_some());
                assert!(
                    arch.blast_doors.len() >= 4,
                    "{layout:?}/{map_size:?}: expected >= 4 blast doors"
                );
                // All CPs must be reachable in NavGraph from node 0
                for (cp, &dist) in arch.nav.dist_to_cp[0].iter().enumerate().take(test_cps) {
                    assert!(
                        dist.is_finite(),
                        "{layout:?}/{map_size:?}: NavGraph cannot reach CP {cp} from CP 0"
                    );
                }
            }
            sigs.sort_unstable();
            sigs.dedup();
            assert_eq!(
                sigs.len(),
                6,
                "{map_size:?}: all 6 indoor macro-topologies must produce distinct floorplans"
            );
        }

        // Verify Small < Medium < Large physical span & carved cell area
        let s_fp = Floorplan::generate_with_size(
            77,
            IndoorLayoutKind::RingComplex,
            MapSize::Small,
            None,
            OwnershipRegime::ContestedFrontline,
        );
        let m_fp = Floorplan::generate_with_size(
            77,
            IndoorLayoutKind::RingComplex,
            MapSize::Medium,
            None,
            OwnershipRegime::ContestedFrontline,
        );
        let l_fp = Floorplan::generate_with_size(
            77,
            IndoorLayoutKind::RingComplex,
            MapSize::Large,
            None,
            OwnershipRegime::ContestedFrontline,
        );
        assert!(s_fp.grid_w < m_fp.grid_w && m_fp.grid_w < l_fp.grid_w);
        assert!(s_fp.grid_h < m_fp.grid_h && m_fp.grid_h < l_fp.grid_h);
        let span = |fp: &Floorplan| -> f32 {
            (fp.cp_world_xz[fp.cp_count - 1] - fp.cp_world_xz[0]).length()
        };
        assert!(span(&s_fp) < span(&m_fp) && span(&m_fp) < span(&l_fp));
    }

    #[test]
    fn indoor_floorplan_dynamic_3_to_9_cps_and_variable_blank_starts() {
        for cp_n in [3usize, 5, 7, 9] {
            for layout in IndoorLayoutKind::ALL {
                let map = MapSpec::generate(
                    1337,
                    MapOverrides {
                        building_density: Some(BuildingDensity::Indoor),
                        map_size: Some(MapSize::Medium),
                        indoor_layout: Some(layout),
                        cp_count: Some(cp_n),
                        ..MapOverrides::default()
                    },
                );
                assert_eq!(map.cp_count, cp_n);
                assert_eq!(map.cps()[0].initial_faction, Faction::Vanguard);
                assert_eq!(map.cps()[cp_n - 1].initial_faction, Faction::Dominion);
                let arch = build_indoor_base(&map);
                for (cp, &dist) in arch.nav.dist_to_cp[0].iter().enumerate().take(cp_n) {
                    assert!(
                        dist.is_finite(),
                        "{layout:?} ({cp_n} CPs): CP {cp} unreachable in NavGraph"
                    );
                }
            }
        }

        // Across 24 seeds spanning Small/Medium/Large without override, CP & neutral counts vary widely!
        let mut min_cps = usize::MAX;
        let mut max_cps = 0usize;
        let mut min_blank = usize::MAX;
        let mut max_blank = 0usize;
        for s in 1..=24u64 {
            let sz = MapSize::ALL[(s as usize) % MapSize::ALL.len()];
            let map = MapSpec::generate(
                s * 37 + 5,
                MapOverrides {
                    building_density: Some(BuildingDensity::Indoor),
                    map_size: Some(sz),
                    ..MapOverrides::default()
                },
            );
            let blank = map
                .cps()
                .iter()
                .filter(|c| c.initial_faction == Faction::Neutral)
                .count();
            min_cps = min_cps.min(map.cp_count);
            max_cps = max_cps.max(map.cp_count);
            min_blank = min_blank.min(blank);
            max_blank = max_blank.max(blank);
        }
        assert!(
            max_cps - min_cps >= 4,
            "expected varied CP counts across 3..=9, got {min_cps}..={max_cps}"
        );
        assert!(
            min_blank <= 1 && max_blank >= 4,
            "expected both low-blank and high-blank starts, got {min_blank}..={max_blank}"
        );
    }
}
