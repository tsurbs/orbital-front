//! Procedural 3D star-sector galaxy generation for Galactic Campaign Mode (PRD 069).
//!
//! Generates deterministic `5..=18`-planet star sectors (`MAX_PLANETS = 24`) across 4 distinct
//! 3D topologies with Prim MST + flanking slipstream lanes, BFS homeworld hop guarantees,
//! round-robin biome dealing, perk guarantees, hard site ratios (`Indoor <= 25%`), and
//! collision-free pure-uppercase ASCII naming with zero heap allocations.

use crate::math::{PI, Rng, TAU, Vec3};
use crate::terrain_math::{BiomeId, BuildingDensity, IndoorLayoutKind, MapArchetype, MapSize};
use crate::types::Faction;

/// Type alias matching PRD 069 terminology alongside `BuildingDensity`.
pub type MapDensity = BuildingDensity;

pub const MAX_PLANETS: usize = 24;
pub const MAX_LANES: usize = 48;
pub const MAX_SITES_PER_PLANET: usize = 2;
pub const GALAXY_VER: u32 = 1;
pub const SECTOR_MAX_RADIUS_M: f32 = 3_200.0;
pub const MIN_PLANET_GAP_M: f32 = 720.0;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SectorSize {
    Small = 0,
    #[default]
    Medium = 1,
    Large = 2,
}

impl SectorSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    #[inline]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Small),
            1 => Some(Self::Medium),
            2 => Some(Self::Large),
            _ => None,
        }
    }

    #[inline]
    pub const fn next(self) -> Self {
        Self::ALL[((self as usize) + 1) % Self::ALL.len()]
    }

    /// Pure uppercase ASCII (`32..=95`) display label.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Small => "SMALL",
            Self::Medium => "MEDIUM",
            Self::Large => "LARGE",
        }
    }

    /// Inclusive `(min, max)` planet count for this sector size class.
    #[inline]
    pub const fn planet_range(self) -> (usize, usize) {
        match self {
            Self::Small => (5, 7),
            Self::Medium => (8, 12),
            Self::Large => (13, 18),
        }
    }

    /// Minimum BFS hop distance enforced between Vanguard and Dominion Homeworlds.
    #[inline]
    pub const fn min_homeworld_hops(self) -> u8 {
        match self {
            Self::Small => 3,
            Self::Medium => 4,
            Self::Large => 5,
        }
    }

    /// Base starting War Credits (`CR`) before difficulty modifiers.
    #[inline]
    pub const fn starting_credits(self) -> u32 {
        match self {
            Self::Small => 350,
            Self::Medium => 250,
            Self::Large => 250,
        }
    }

    /// Maximum passive supply `CR` awarded per battle.
    #[inline]
    pub const fn passive_supply_cap(self) -> u32 {
        match self {
            Self::Small => 280,
            Self::Medium => 360,
            Self::Large => 440,
        }
    }

    /// Number of battles between AI frontier flashpoint raids.
    #[inline]
    pub const fn ai_raid_cooldown(self) -> u8 {
        match self {
            Self::Small => 1,
            Self::Medium => 1,
            Self::Large => 2,
        }
    }

    /// Whether every 4th battle fortifies an AI Frontier world (`EntrenchedWar`).
    #[inline]
    pub const fn has_midgame_ai_pulse(self) -> bool {
        matches!(self, Self::Large)
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SectorTopology {
    #[default]
    TwinArmSpiral = 0,
    RingNebula = 1,
    ArchipelagoCluster = 2,
    SpineCorridor = 3,
}

impl SectorTopology {
    pub const ALL: [Self; 4] = [
        Self::TwinArmSpiral,
        Self::RingNebula,
        Self::ArchipelagoCluster,
        Self::SpineCorridor,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::TwinArmSpiral => "TWIN-ARM SPIRAL",
            Self::RingNebula => "RING NEBULA",
            Self::ArchipelagoCluster => "ARCHIPELAGO CLUSTER",
            Self::SpineCorridor => "SPINE CORRIDOR",
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PlanetTier {
    Homeworld = 0,
    Core = 1,
    #[default]
    Frontier = 2,
}

impl PlanetTier {
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Homeworld => "HOMEWORLD",
            Self::Core => "CORE WORLD",
            Self::Frontier => "FRONTIER",
        }
    }

    /// Base passive supply War Credits (`CR`) contributed per battle.
    #[inline]
    pub const fn supply_value(self) -> u32 {
        match self {
            Self::Homeworld => 120,
            Self::Core => 90,
            Self::Frontier => 60,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PlanetOwner {
    #[default]
    Neutral = 0,
    Vanguard = 1,
    Dominion = 2,
}

impl PlanetOwner {
    #[inline]
    pub const fn from_faction(f: Faction) -> Self {
        match f {
            Faction::Vanguard => Self::Vanguard,
            Faction::Dominion => Self::Dominion,
            Faction::Neutral => Self::Neutral,
        }
    }

    #[inline]
    pub const fn to_faction(self) -> Faction {
        match self {
            Self::Neutral => Faction::Neutral,
            Self::Vanguard => Faction::Vanguard,
            Self::Dominion => Faction::Dominion,
        }
    }

    #[inline]
    pub const fn to_bits(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            0 => Some(Self::Neutral),
            1 => Some(Self::Vanguard),
            2 => Some(Self::Dominion),
            _ => None,
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Neutral => "NEUTRAL",
            Self::Vanguard => "VANGUARD",
            Self::Dominion => "DOMINION",
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanetPerk {
    Shipyard = 0,
    Munitions = 1,
    Refinery = 2,
    SpecOpsAcademy = 3,
    SensorRelay = 4,
}

impl PlanetPerk {
    /// Priority-ordered perk deck (`Shipyard > Munitions > Refinery > SpecOpsAcademy > SensorRelay`).
    pub const ALL: [Self; 5] = [
        Self::Shipyard,
        Self::Munitions,
        Self::Refinery,
        Self::SpecOpsAcademy,
        Self::SensorRelay,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Shipyard => "SHIPYARD",
            Self::Munitions => "MUNITIONS DEPOT",
            Self::Refinery => "REFINERY",
            Self::SpecOpsAcademy => "SPEC-OPS ACADEMY",
            Self::SensorRelay => "SENSOR RELAY",
        }
    }

    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Shipyard => "SHIPYARD",
            Self::Munitions => "MUNITIONS",
            Self::Refinery => "REFINERY",
            Self::SpecOpsAcademy => "SPEC-OPS",
            Self::SensorRelay => "SENSOR RELAY",
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LightingMood {
    #[default]
    Day = 0,
    Dusk = 1,
    Night = 2,
}

impl LightingMood {
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Day => "DAY",
            Self::Dusk => "DUSK",
            Self::Night => "NIGHT",
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SiteRole {
    #[default]
    CityMixed = 0,
    FrontierOutdoor = 1,
    CitadelIndoor = 2,
}

impl SiteRole {
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::CityMixed => "CITY",
            Self::FrontierOutdoor => "OUTPOST",
            Self::CitadelIndoor => "CITADEL",
        }
    }

    #[inline]
    pub const fn density(self) -> BuildingDensity {
        match self {
            Self::CityMixed => BuildingDensity::Mixed,
            Self::FrontierOutdoor => BuildingDensity::Outdoor,
            Self::CitadelIndoor => BuildingDensity::Indoor,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiteNode {
    pub name_buf: [u8; 28],
    pub name_len: u8,
    pub role: SiteRole,
    pub density: MapDensity,
    pub map_size: MapSize,
    pub city_skyline: bool,
    pub battle_seed: u64,
    pub archetype_hint: MapArchetype,
    pub layout_hint: IndoorLayoutKind,
}

impl Default for SiteNode {
    fn default() -> Self {
        Self {
            name_buf: [0; 28],
            name_len: 0,
            role: SiteRole::CityMixed,
            density: BuildingDensity::Mixed,
            map_size: MapSize::Medium,
            city_skyline: false,
            battle_seed: 0,
            archetype_hint: MapArchetype::CanyonCitadel,
            layout_hint: IndoorLayoutKind::RingComplex,
        }
    }
}

impl SiteNode {
    #[inline]
    pub fn name(&self) -> &str {
        let len = (self.name_len as usize).min(self.name_buf.len());
        core::str::from_utf8(&self.name_buf[..len]).unwrap_or("OUTPOST")
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanetNode {
    pub id: u8,
    pub name_buf: [u8; 24],
    pub name_len: u8,
    pub pos: Vec3,
    pub radius_m: f32,
    pub axial_tilt_rad: f32,
    pub spin_phase: f32,
    pub has_ring: bool,
    pub ring_is_cryo: bool,
    pub asteroid_belt_count: u8,
    pub tint_jitter: [f32; 3],
    pub biome: BiomeId,
    pub mood: LightingMood,
    pub tier: PlanetTier,
    pub perk: Option<PlanetPerk>,
    pub adj_mask: u32,
    pub site_count: u8,
    pub sites: [SiteNode; MAX_SITES_PER_PLANET],
}

impl Default for PlanetNode {
    fn default() -> Self {
        Self {
            id: 0,
            name_buf: [0; 24],
            name_len: 0,
            pos: Vec3::ZERO,
            radius_m: 120.0,
            axial_tilt_rad: 0.0,
            spin_phase: 0.0,
            has_ring: false,
            ring_is_cryo: false,
            asteroid_belt_count: 0,
            tint_jitter: [1.0, 1.0, 1.0],
            biome: BiomeId::RedCanyon,
            mood: LightingMood::Day,
            tier: PlanetTier::Frontier,
            perk: None,
            adj_mask: 0,
            site_count: 1,
            sites: [SiteNode::default(); MAX_SITES_PER_PLANET],
        }
    }
}

impl PlanetNode {
    #[inline]
    pub fn name(&self) -> &str {
        let len = (self.name_len as usize).min(self.name_buf.len());
        core::str::from_utf8(&self.name_buf[..len]).unwrap_or("SECTOR")
    }

    #[inline]
    pub fn sites_slice(&self) -> &[SiteNode] {
        let count = (self.site_count as usize).min(MAX_SITES_PER_PLANET);
        &self.sites[..count]
    }

    #[inline]
    pub const fn is_adjacent(&self, other: usize) -> bool {
        other < MAX_PLANETS && (self.adj_mask & (1u32 << other)) != 0
    }

    #[inline]
    pub const fn degree(&self) -> u32 {
        self.adj_mask.count_ones()
    }

    /// Pure uppercase ASCII (`32..=95`) 1-line Frontier Dispatch tag derived purely from
    /// ownership, tier, site role, and flashpoint state.
    #[inline]
    pub fn dispatch_label(
        &self,
        owner: PlanetOwner,
        is_defense_flashpoint: bool,
        player_faction: Faction,
    ) -> &'static str {
        if is_defense_flashpoint {
            return "DISTRESS RAID";
        }
        let player_owner = PlanetOwner::from_faction(player_faction);
        if owner == player_owner {
            return "FRIENDLY PORT";
        }
        if owner == PlanetOwner::Neutral {
            return "UNCLAIMED FRONTIER";
        }
        match self.tier {
            PlanetTier::Homeworld => "CITADEL ASSAULT",
            PlanetTier::Core => "SKYLINE SIEGE",
            PlanetTier::Frontier => match self.sites[0].role {
                SiteRole::CitadelIndoor => "CITADEL ASSAULT",
                SiteRole::FrontierOutdoor => "ORBITAL BLOCKADE",
                SiteRole::CityMixed => {
                    if self.has_ring || self.asteroid_belt_count >= 10 {
                        "ORBITAL BLOCKADE"
                    } else {
                        "SKYLINE SIEGE"
                    }
                }
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct Galaxy {
    pub planets: [PlanetNode; MAX_PLANETS],
    pub lanes: [(u8, u8); MAX_LANES],
    pub planet_count: u8,
    pub lane_count: u8,
    pub vanguard_home: u8,
    pub dominion_home: u8,
    pub topology: SectorTopology,
    pub seed: u64,
    pub size_class: SectorSize,
}

impl Default for Galaxy {
    fn default() -> Self {
        Self {
            planets: [PlanetNode::default(); MAX_PLANETS],
            lanes: [(0, 0); MAX_LANES],
            planet_count: 0,
            lane_count: 0,
            vanguard_home: 0,
            dominion_home: 0,
            topology: SectorTopology::TwinArmSpiral,
            seed: 0,
            size_class: SectorSize::Medium,
        }
    }
}

impl Galaxy {
    #[inline]
    pub fn planets_slice(&self) -> &[PlanetNode] {
        let count = (self.planet_count as usize).min(MAX_PLANETS);
        &self.planets[..count]
    }

    #[inline]
    pub fn lanes_slice(&self) -> &[(u8, u8)] {
        let count = (self.lane_count as usize).min(MAX_LANES);
        &self.lanes[..count]
    }

    #[inline]
    pub const fn homeworld_for(&self, faction: Faction) -> u8 {
        match faction {
            Faction::Dominion => self.dominion_home,
            Faction::Vanguard | Faction::Neutral => self.vanguard_home,
        }
    }

    /// Computes BFS shortest-path hop distance between `src` and `dst`.
    #[inline(never)]
    pub fn bfs_distance(&self, src: u8, dst: u8) -> Option<u8> {
        let n = (self.planet_count as usize).min(MAX_PLANETS);
        let s = src as usize;
        let t = dst as usize;
        if s >= n || t >= n {
            return None;
        }
        if s == t {
            return Some(0);
        }
        let mut dist = [u8::MAX; MAX_PLANETS];
        let mut queue = [0u8; MAX_PLANETS];
        let mut head = 0usize;
        let mut tail = 0usize;
        dist[s] = 0;
        queue[tail] = src;
        tail += 1;

        while head < tail {
            let cur = queue[head] as usize;
            head += 1;
            let next_d = dist[cur].saturating_add(1);
            let mask = self.planets[cur].adj_mask;
            for (nxt, d_slot) in dist.iter_mut().enumerate().take(n) {
                if (mask & (1u32 << nxt)) != 0 && *d_slot == u8::MAX {
                    if nxt == t {
                        return Some(next_d);
                    }
                    *d_slot = next_d;
                    queue[tail] = nxt as u8;
                    tail += 1;
                }
            }
        }
        None
    }

    /// Returns deterministic 3-state starting ownership (`Neutral` / `Vanguard` / `Dominion`):
    /// each faction holds its Homeworld + `clamp(floor(N / 6), 1, 2)` nearest Frontier worlds
    /// (`Small: 1`, `Medium: 1–2`, `Large: 2`), leaving middle worlds `Neutral`.
    #[inline(never)]
    pub fn initial_owners(&self) -> [PlanetOwner; MAX_PLANETS] {
        let mut owners = [PlanetOwner::Neutral; MAX_PLANETS];
        let n = (self.planet_count as usize).min(MAX_PLANETS);
        if n == 0 {
            return owners;
        }
        let van_h = self.vanguard_home as usize;
        let dom_h = self.dominion_home as usize;
        owners[van_h] = PlanetOwner::Vanguard;
        owners[dom_h] = PlanetOwner::Dominion;

        let extra_per_side = (n / 6).clamp(1, 2);
        let mut assigned = 2usize;

        for _ in 0..extra_per_side {
            for &(home, owner) in &[
                (van_h, PlanetOwner::Vanguard),
                (dom_h, PlanetOwner::Dominion),
            ] {
                if assigned + 1 >= n {
                    break;
                }
                let home_pos = self.planets[home].pos;
                let mut best_idx: Option<usize> = None;
                let mut best_rank = (u8::MAX, u8::MAX, f32::INFINITY);

                for (i, planet) in self.planets[..n].iter().enumerate() {
                    if owners[i] != PlanetOwner::Neutral || planet.tier == PlanetTier::Homeworld {
                        continue;
                    }
                    let hops = self.bfs_distance(home as u8, i as u8).unwrap_or(u8::MAX);
                    let tier_pen = if planet.tier == PlanetTier::Frontier {
                        0u8
                    } else {
                        1u8
                    };
                    let adj_pen = if hops == 1 { 0u8 } else { hops };
                    let dist_sq = planet.pos.distance_squared(home_pos);
                    let rank = (adj_pen, tier_pen, dist_sq);
                    let better = match best_idx {
                        None => true,
                        Some(_) => {
                            rank.0 < best_rank.0
                                || (rank.0 == best_rank.0 && rank.1 < best_rank.1)
                                || (rank.0 == best_rank.0
                                    && rank.1 == best_rank.1
                                    && rank.2 < best_rank.2)
                        }
                    };
                    if better {
                        best_idx = Some(i);
                        best_rank = rank;
                    }
                }
                if let Some(pick) = best_idx {
                    owners[pick] = owner;
                    assigned += 1;
                }
            }
        }
        owners
    }
}

// ============================================================================
// Pure Uppercase ASCII Naming Tables (Zero Heap Allocation, Zero Duplicates)
// ============================================================================

const PLANET_ROOTS: [&str; 24] = [
    "KESTREL", "VALKYRIE", "HYPERION", "CORVUS", "SOLARIS", "TALON", "ORION", "APEX", "DRACO",
    "BASTION", "VORTEX", "AEGIS", "NOVA", "ZENITH", "TITAN", "HELIOS", "CYGNUS", "VULCAN",
    "PROXIMA", "ALTAIR", "VEGA", "RIGEL", "ANTARES", "POLARIS",
];

const PLANET_EPITHETS: [&str; 16] = [
    "PRIME", "REACH", "HOLD", "DRIFT", "GATE", "CREST", "SPIRE", "VERGE", "FALLS", "CROWN", "DEEP",
    "WATCH", "FORGE", "SHELF", "VALE", "POINT",
];

const CITY_PREFIXES: [&str; 12] = [
    "NEO", "SKY", "HIGH", "STAR", "SOLAR", "IRON", "CROWN", "APEX", "GRAND", "METRO", "ARC", "PORT",
];

const CITY_SUFFIXES: [&str; 12] = [
    "SPIRE",
    "PLAZA",
    "TOWERS",
    "HAVEN",
    "WARD",
    "ARCADE",
    "BASIN",
    "CROSSING",
    "HEIGHTS",
    "CORE",
    "CONCOURSE",
    "PROMENADE",
];

const OUTPOST_PREFIXES: [&str; 12] = [
    "RED", "IRON", "OUTER", "FROST", "ASH", "DUST", "RIDGE", "MESA", "VALLEY", "CANYON", "DELTA",
    "ECHO",
];

const OUTPOST_SUFFIXES: [&str; 12] = [
    "OUTPOST", "STATION", "GARRISON", "DEPOT", "WATCH", "BASE", "PASS", "LANDING", "CAMP", "RELAY",
    "OVERLOOK", "POST",
];

const CITADEL_PREFIXES: [&str; 12] = [
    "DEEP", "VAULT", "AEGIS", "TITAN", "OMEGA", "ALPHA", "PRIME", "FORGE", "SHIELD", "OBSIDIAN",
    "IRON", "APEX",
];

const CITADEL_SUFFIXES: [&str; 12] = [
    "CITADEL",
    "BUNKER",
    "REACTOR",
    "COMPLEX",
    "STRONGHOLD",
    "COMMAND",
    "NEXUS",
    "CHAMBER",
    "FORTRESS",
    "SECTOR",
    "DECK",
    "CONDUIT",
];

const ROMAN_FALLBACKS: [&str; 8] = ["II", "III", "IV", "V", "VI", "VII", "VIII", "IX"];

#[inline]
fn write_compound_name<const N: usize>(
    a: &str,
    b: &str,
    roman: Option<&str>,
    out: &mut [u8; N],
) -> u8 {
    out.fill(0);
    let mut pos = 0usize;
    for &byte in a.as_bytes() {
        if pos >= N {
            break;
        }
        out[pos] = byte;
        pos += 1;
    }
    if pos < N {
        out[pos] = b' ';
        pos += 1;
    }
    for &byte in b.as_bytes() {
        if pos >= N {
            break;
        }
        out[pos] = byte;
        pos += 1;
    }
    if let Some(rom) = roman {
        if pos < N {
            out[pos] = b' ';
            pos += 1;
        }
        for &byte in rom.as_bytes() {
            if pos >= N {
                break;
            }
            out[pos] = byte;
            pos += 1;
        }
    }
    pos as u8
}

#[inline]
fn name_exists_in_planets(
    planets: &[PlanetNode],
    count: usize,
    cand: &[u8; 24],
    cand_len: u8,
) -> bool {
    let clen = cand_len as usize;
    for p in planets.iter().take(count) {
        if p.name_len == cand_len && p.name_buf[..clen] == cand[..clen] {
            return true;
        }
    }
    false
}

#[inline]
fn name_exists_in_sites(
    planets: &[PlanetNode],
    planet_count: usize,
    cand: &[u8; 28],
    cand_len: u8,
) -> bool {
    let clen = cand_len as usize;
    for p in planets.iter().take(planet_count) {
        let sc = (p.site_count as usize).min(MAX_SITES_PER_PLANET);
        for s in p.sites.iter().take(sc) {
            if s.name_len == cand_len && s.name_buf[..clen] == cand[..clen] {
                return true;
            }
        }
    }
    false
}

/// Resolves a deterministic collision-free planet name (probe across 24x16 + Roman II..IX fallback).
#[inline(never)]
pub(crate) fn pick_unique_planet_name(
    planets: &[PlanetNode],
    assigned_count: usize,
    start_root: usize,
    start_epithet: usize,
) -> ([u8; 24], u8) {
    let mut buf = [0u8; 24];
    let total = PLANET_ROOTS.len() * PLANET_EPITHETS.len();
    let start = (start_root % PLANET_ROOTS.len()) * PLANET_EPITHETS.len()
        + (start_epithet % PLANET_EPITHETS.len());
    for probe in 0..total {
        let idx = (start + probe) % total;
        let r = idx / PLANET_EPITHETS.len();
        let e = idx % PLANET_EPITHETS.len();
        let len = write_compound_name(PLANET_ROOTS[r], PLANET_EPITHETS[e], None, &mut buf);
        if !name_exists_in_planets(planets, assigned_count, &buf, len) {
            return (buf, len);
        }
    }
    let r = start_root % PLANET_ROOTS.len();
    let e = start_epithet % PLANET_EPITHETS.len();
    for &rom in &ROMAN_FALLBACKS {
        let len = write_compound_name(PLANET_ROOTS[r], PLANET_EPITHETS[e], Some(rom), &mut buf);
        if !name_exists_in_planets(planets, assigned_count, &buf, len) {
            return (buf, len);
        }
    }
    let len = write_compound_name(PLANET_ROOTS[r], PLANET_EPITHETS[e], Some("IX"), &mut buf);
    (buf, len)
}

#[inline(never)]
fn pick_unique_site_name(
    planets: &[PlanetNode],
    planet_count: usize,
    role: SiteRole,
    start_pre: usize,
    start_suf: usize,
) -> ([u8; 28], u8) {
    let (prefixes, suffixes) = match role {
        SiteRole::CityMixed => (&CITY_PREFIXES, &CITY_SUFFIXES),
        SiteRole::FrontierOutdoor => (&OUTPOST_PREFIXES, &OUTPOST_SUFFIXES),
        SiteRole::CitadelIndoor => (&CITADEL_PREFIXES, &CITADEL_SUFFIXES),
    };
    let mut buf = [0u8; 28];
    let total = prefixes.len() * suffixes.len();
    let start = (start_pre % prefixes.len()) * suffixes.len() + (start_suf % suffixes.len());
    for probe in 0..total {
        let idx = (start + probe) % total;
        let p = idx / suffixes.len();
        let s = idx % suffixes.len();
        let len = write_compound_name(prefixes[p], suffixes[s], None, &mut buf);
        if !name_exists_in_sites(planets, planet_count, &buf, len) {
            return (buf, len);
        }
    }
    let p = start_pre % prefixes.len();
    let s = start_suf % suffixes.len();
    for &rom in &ROMAN_FALLBACKS {
        let len = write_compound_name(prefixes[p], suffixes[s], Some(rom), &mut buf);
        if !name_exists_in_sites(planets, planet_count, &buf, len) {
            return (buf, len);
        }
    }
    let len = write_compound_name(prefixes[p], suffixes[s], Some("IX"), &mut buf);
    (buf, len)
}

// ============================================================================
// Topology Position Placement, Relaxation & Slipstream Graph Construction
// ============================================================================

#[inline]
fn mix_u64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[inline]
fn clamp_to_sector(v: Vec3, max_r: f32) -> Vec3 {
    let len_sq = v.length_squared();
    if len_sq > max_r * max_r {
        v * (max_r / len_sq.sqrt())
    } else {
        v
    }
}

#[inline(never)]
fn place_topology_positions(
    topology: SectorTopology,
    n: usize,
    attempt: u64,
    rng: &mut Rng,
    out: &mut [Vec3; MAX_PLANETS],
) {
    let rot_yaw = rng.range_f32(0.0, TAU);
    let cy = rot_yaw.cos();
    let sy = rot_yaw.sin();
    let rotate_xz = |p: Vec3| Vec3::new(p.x * cy - p.z * sy, p.y, p.x * sy + p.z * cy);

    match topology {
        SectorTopology::TwinArmSpiral => {
            for (i, slot) in out.iter_mut().take(n).enumerate() {
                let arm = (i % 2) as f32;
                let arm_idx = i / 2;
                let arm_count = n.div_ceil(2).max(1);
                let t = if arm_count <= 1 {
                    1.0
                } else {
                    (arm_idx as f32) / ((arm_count - 1) as f32)
                };
                let r = 680.0 + t * 2_260.0 + rng.range_f32(-140.0, 140.0);
                let theta = arm * PI + t * 2.35 + rng.range_f32(-0.18, 0.18);
                let y = rng.range_f32(-280.0, 280.0) * (0.4 + 0.6 * t);
                *slot = rotate_xz(Vec3::new(r * theta.cos(), y, r * theta.sin()));
            }
        }
        SectorTopology::RingNebula => {
            let inner_count = if n >= 9 { 2 } else { 1 };
            let tilt = rng.range_f32(-0.26, 0.26);
            let ct = tilt.cos();
            let st = tilt.sin();
            for (i, slot) in out.iter_mut().take(inner_count).enumerate() {
                let ang = (i as f32) * PI + rng.range_f32(-0.3, 0.3);
                let r = if inner_count == 1 {
                    rng.range_f32(0.0, 280.0)
                } else {
                    rng.range_f32(460.0, 680.0)
                };
                let y = rng.range_f32(-180.0, 180.0);
                *slot = rotate_xz(Vec3::new(r * ang.cos(), y, r * ang.sin()));
            }
            let outer_count = n - inner_count;
            for (k, slot) in out.iter_mut().take(n).skip(inner_count).enumerate() {
                let base_ang = (k as f32 / outer_count.max(1) as f32) * TAU;
                let ang = base_ang + rng.range_f32(-0.12, 0.12);
                let r = rng.range_f32(1_850.0, 2_820.0);
                let x = r * ang.cos();
                let z0 = r * ang.sin();
                let y = z0 * st + rng.range_f32(-160.0, 160.0);
                let z = z0 * ct;
                *slot = rotate_xz(Vec3::new(x, y, z));
            }
        }
        SectorTopology::ArchipelagoCluster => {
            let clusters = if n <= 7 { 3 } else { 4 };
            let mut centers = [Vec3::ZERO; 4];
            for (c, center) in centers.iter_mut().take(clusters).enumerate() {
                let ang = (c as f32 / clusters as f32) * TAU + rng.range_f32(-0.20, 0.20);
                let r = rng.range_f32(1_650.0, 2_280.0);
                let y = if c % 2 == 0 {
                    rng.range_f32(60.0, 260.0)
                } else {
                    rng.range_f32(-260.0, -60.0)
                };
                *center = rotate_xz(Vec3::new(r * ang.cos(), y, r * ang.sin()));
            }
            for (i, slot) in out.iter_mut().take(n).enumerate() {
                let c = i % clusters;
                let local_idx = i / clusters;
                let local_ang = (local_idx as f32) * 2.15 + rng.range_f32(-0.3, 0.3);
                let local_r = if local_idx == 0 {
                    rng.range_f32(120.0, 320.0)
                } else {
                    rng.range_f32(520.0, 860.0)
                };
                let off = Vec3::new(
                    local_r * local_ang.cos(),
                    rng.range_f32(-240.0, 240.0),
                    local_r * local_ang.sin(),
                );
                *slot = centers[c] + off;
            }
        }
        SectorTopology::SpineCorridor => {
            for (i, slot) in out.iter_mut().take(n).enumerate() {
                let t = if n <= 1 {
                    0.5
                } else {
                    (i as f32) / ((n - 1) as f32)
                };
                let x = -2_920.0 + t * 5_840.0 + rng.range_f32(-90.0, 90.0);
                let side = if i % 2 == 0 { 1.0 } else { -1.0 };
                let z = side * rng.range_f32(280.0, 880.0);
                let y = -side * rng.range_f32(140.0, 340.0);
                *slot = rotate_xz(Vec3::new(x, y, z));
            }
        }
    }

    // On later re-salt attempts, gently elongate along the X axis to widen diameter hops.
    if attempt >= 6 {
        for slot in out.iter_mut().take(n) {
            slot.x *= 1.16;
            slot.z *= 0.84;
        }
    }
}

/// Deterministic fallback layout guaranteed to satisfy `r <= 3200 m`, `gap >= 720 m`, and `hops >= 5`.
#[inline(never)]
fn place_guaranteed_spine_fallback(n: usize, out: &mut [Vec3; MAX_PLANETS]) {
    for (i, slot) in out.iter_mut().take(n).enumerate() {
        let t = if n <= 1 {
            0.5
        } else {
            (i as f32) / ((n - 1) as f32)
        };
        let x = -2_900.0 + t * 5_800.0;
        let lane = i % 3;
        let z = match lane {
            0 => -760.0,
            1 => 0.0,
            _ => 760.0,
        };
        let y = if i % 2 == 0 { 260.0 } else { -260.0 };
        *slot = clamp_to_sector(Vec3::new(x, y, z), 3_160.0);
    }
}

/// Enforces `pos.length() <= 3_180 m` and pairwise spacing `>= 720 m` via deterministic relaxation.
#[inline(never)]
fn relax_positions(pos: &mut [Vec3; MAX_PLANETS], n: usize) -> bool {
    const TARGET_GAP: f32 = MIN_PLANET_GAP_M + 24.0;
    const MAX_R: f32 = SECTOR_MAX_RADIUS_M - 20.0;

    for slot in pos.iter_mut().take(n) {
        *slot = clamp_to_sector(*slot, MAX_R);
    }

    for _iter in 0..80 {
        let mut any_overlap = false;
        for i in 0..n {
            for j in (i + 1)..n {
                let delta = pos[j] - pos[i];
                let d_sq = delta.length_squared();
                if d_sq < TARGET_GAP * TARGET_GAP {
                    any_overlap = true;
                    let (dir, dist) = if d_sq < 1e-4 {
                        let ang = ((i * 7 + j * 13) as f32) * 0.9;
                        (Vec3::new(ang.cos(), 0.25, ang.sin()).normalize(), 0.0)
                    } else {
                        let d = d_sq.sqrt();
                        (delta / d, d)
                    };
                    let push = (TARGET_GAP - dist) * 0.52;
                    pos[i] = clamp_to_sector(pos[i] - dir * push, MAX_R);
                    pos[j] = clamp_to_sector(pos[j] + dir * push, MAX_R);
                }
            }
        }
        if !any_overlap {
            break;
        }
    }

    for i in 0..n {
        if pos[i].length() > SECTOR_MAX_RADIUS_M {
            return false;
        }
        for j in (i + 1)..n {
            if pos[i].distance(pos[j]) < MIN_PLANET_GAP_M {
                return false;
            }
        }
    }
    true
}

#[inline(never)]
fn bfs_hops_from_masks(adj: &[u32; MAX_PLANETS], n: usize, src: usize, dst: usize) -> Option<u8> {
    if src == dst {
        return Some(0);
    }
    let mut dist = [u8::MAX; MAX_PLANETS];
    let mut queue = [0u8; MAX_PLANETS];
    let mut head = 0usize;
    let mut tail = 0usize;
    dist[src] = 0;
    queue[tail] = src as u8;
    tail += 1;

    while head < tail {
        let cur = queue[head] as usize;
        head += 1;
        let next_d = dist[cur].saturating_add(1);
        let mask = adj[cur];
        for (nxt, d_slot) in dist.iter_mut().enumerate().take(n) {
            if (mask & (1u32 << nxt)) != 0 && *d_slot == u8::MAX {
                if nxt == dst {
                    return Some(next_d);
                }
                *d_slot = next_d;
                queue[tail] = nxt as u8;
                tail += 1;
            }
        }
    }
    None
}

type SlipstreamGraph = ([u32; MAX_PLANETS], [(u8, u8); MAX_LANES], u8);

/// Builds Prim MST (`degree <= 4`) + `floor(N / 3)` short flanking cross-edges while preserving
/// `bfs_distance(van_home, dom_home) >= min_hops`.
#[inline(never)]
fn build_slipstream_graph(
    pos: &[Vec3; MAX_PLANETS],
    n: usize,
    van_home: usize,
    dom_home: usize,
    min_hops: u8,
) -> Option<SlipstreamGraph> {
    let mut adj = [0u32; MAX_PLANETS];
    let mut deg = [0u8; MAX_PLANETS];
    let mut lanes = [(0u8, 0u8); MAX_LANES];
    let mut lane_count = 0usize;
    let mut visited = [false; MAX_PLANETS];
    visited[van_home] = true;

    // 1. Prim MST with degree <= 4 constraint
    for _ in 1..n {
        let mut best_edge: Option<(usize, usize, f32)> = None;
        for u in 0..n {
            if !visited[u] || deg[u] >= 4 {
                continue;
            }
            for v in 0..n {
                if visited[v] {
                    continue;
                }
                let d_sq = pos[u].distance_squared(pos[v]);
                let better = match best_edge {
                    None => true,
                    Some((_, _, bd)) => d_sq < bd,
                };
                if better {
                    best_edge = Some((u, v, d_sq));
                }
            }
        }
        let (u, v, _) = best_edge?;
        visited[v] = true;
        adj[u] |= 1u32 << v;
        adj[v] |= 1u32 << u;
        deg[u] += 1;
        deg[v] += 1;
        let (a, b) = if u < v {
            (u as u8, v as u8)
        } else {
            (v as u8, u as u8)
        };
        if lane_count < MAX_LANES {
            lanes[lane_count] = (a, b);
            lane_count += 1;
        }
    }

    // Verify MST satisfies homeworld BFS hop guard before adding flanks
    let mst_hops = bfs_hops_from_masks(&adj, n, van_home, dom_home)?;
    if mst_hops < min_hops {
        return None;
    }

    // 2. Add up to floor(N / 3) shortest flanking cross-edges keeping deg <= 4 and hops >= min_hops
    let target_extra = n / 3;
    let mut added = 0usize;
    let mut cand_edges = [(0u8, 0u8, f32::INFINITY); MAX_PLANETS * MAX_PLANETS / 2];
    let mut cand_count = 0usize;

    for u in 0..n {
        for v in (u + 1)..n {
            if (adj[u] & (1u32 << v)) == 0 && cand_count < cand_edges.len() {
                cand_edges[cand_count] = (u as u8, v as u8, pos[u].distance_squared(pos[v]));
                cand_count += 1;
            }
        }
    }

    // Deterministic insertion sort by ascending distance
    for i in 1..cand_count {
        let key = cand_edges[i];
        let mut j = i;
        while j > 0 && cand_edges[j - 1].2 > key.2 {
            cand_edges[j] = cand_edges[j - 1];
            j -= 1;
        }
        cand_edges[j] = key;
    }

    for &(ua, vb, _) in cand_edges.iter().take(cand_count) {
        if added >= target_extra || lane_count >= MAX_LANES {
            break;
        }
        let u = ua as usize;
        let v = vb as usize;
        if deg[u] >= 4 || deg[v] >= 4 {
            continue;
        }
        // Tentatively add and verify BFS hop guard still holds
        adj[u] |= 1u32 << v;
        adj[v] |= 1u32 << u;
        let hops = bfs_hops_from_masks(&adj, n, van_home, dom_home).unwrap_or(0);
        if hops >= min_hops {
            deg[u] += 1;
            deg[v] += 1;
            lanes[lane_count] = (ua, vb);
            lane_count += 1;
            added += 1;
        } else {
            adj[u] &= !(1u32 << v);
            adj[v] &= !(1u32 << u);
        }
    }

    Some((adj, lanes, lane_count as u8))
}

#[inline]
fn shuffle_slice<T: Copy>(slice: &mut [T], rng: &mut Rng) {
    for i in (1..slice.len()).rev() {
        let j = rng.range_usize(0, i + 1);
        slice.swap(i, j);
    }
}

/// Generates a deterministic, invariant-verified `N`-planet 3D star sector (`5..=18` worlds).
#[inline(never)]
pub fn generate_galaxy(seed: u64, size: SectorSize) -> Galaxy {
    let base_seed = mix_u64(seed ^ ((size as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)));
    let mut meta_rng = Rng::from_seed(base_seed);
    let (min_n, max_n) = size.planet_range();
    let n = meta_rng.range_usize(min_n, max_n + 1);
    let topology = SectorTopology::ALL[meta_rng.range_usize(0, SectorTopology::ALL.len())];
    let min_hops = size.min_homeworld_hops();

    let mut chosen_pos = [Vec3::ZERO; MAX_PLANETS];
    let mut chosen_adj = [0u32; MAX_PLANETS];
    let mut chosen_lanes = [(0u8, 0u8); MAX_LANES];
    let mut chosen_lane_count = 0u8;
    let mut van_home = 0usize;
    let mut dom_home = n - 1;
    let mut found = false;

    for attempt in 0..16u64 {
        let attempt_seed = mix_u64(base_seed ^ attempt.wrapping_mul(0x517C_C1B7_2722_0A95));
        let mut pos_rng = Rng::from_seed(attempt_seed);
        let mut pos = [Vec3::ZERO; MAX_PLANETS];
        place_topology_positions(topology, n, attempt, &mut pos_rng, &mut pos);
        if !relax_positions(&mut pos, n) {
            continue;
        }

        // Diameter pair for Homeworlds
        let mut best_a = 0usize;
        let mut best_b = 1usize;
        let mut best_d_sq = -1.0f32;
        for a in 0..n {
            for b in (a + 1)..n {
                let d_sq = pos[a].distance_squared(pos[b]);
                if d_sq > best_d_sq {
                    best_d_sq = d_sq;
                    best_a = a;
                    best_b = b;
                }
            }
        }
        // Keep Vanguard consistently on the -X side (deterministic tie-break)
        let (vh, dh) = if pos[best_a].x <= pos[best_b].x {
            (best_a, best_b)
        } else {
            (best_b, best_a)
        };

        if let Some((adj, lanes, lc)) = build_slipstream_graph(&pos, n, vh, dh, min_hops) {
            chosen_pos = pos;
            chosen_adj = adj;
            chosen_lanes = lanes;
            chosen_lane_count = lc;
            van_home = vh;
            dom_home = dh;
            found = true;
            break;
        }
    }

    if !found {
        place_guaranteed_spine_fallback(n, &mut chosen_pos);
        let _ = relax_positions(&mut chosen_pos, n);
        van_home = 0;
        dom_home = n - 1;
        if let Some((adj, lanes, lc)) =
            build_slipstream_graph(&chosen_pos, n, van_home, dom_home, min_hops)
        {
            chosen_adj = adj;
            chosen_lanes = lanes;
            chosen_lane_count = lc;
        } else {
            // Pure path fallback guarantees hops = n - 1 >= min_hops
            chosen_adj = [0u32; MAX_PLANETS];
            chosen_lane_count = 0;
            for i in 0..(n - 1) {
                chosen_adj[i] |= 1u32 << (i + 1);
                chosen_adj[i + 1] |= 1u32 << i;
                chosen_lanes[i] = (i as u8, (i + 1) as u8);
                chosen_lane_count += 1;
            }
        }
    }

    let mut det_rng = Rng::from_seed(mix_u64(base_seed ^ 0x4741_4C41_5859_3031));
    let mut galaxy = Galaxy {
        planets: [PlanetNode::default(); MAX_PLANETS],
        lanes: chosen_lanes,
        planet_count: n as u8,
        lane_count: chosen_lane_count,
        vanguard_home: van_home as u8,
        dominion_home: dom_home as u8,
        topology,
        seed,
        size_class: size,
    };

    // Tier assignment: 2 Homeworlds, round(N * 0.25).clamp(1, 5) Core worlds (highest-degree hubs), rest Frontier
    let core_count = ((n as f32 * 0.25).round() as usize)
        .clamp(1, 5)
        .min(n.saturating_sub(2));

    let mut internal_nodes = [0usize; MAX_PLANETS];
    let mut internal_len = 0usize;
    for i in 0..n {
        if i != van_home && i != dom_home {
            internal_nodes[internal_len] = i;
            internal_len += 1;
        }
    }

    // Sort internal nodes by degree DESC, then centrality (closest to midpoint) ASC
    let van_pos = chosen_pos[van_home];
    let dom_pos = chosen_pos[dom_home];
    for i in 1..internal_len {
        let key = internal_nodes[i];
        let key_deg = chosen_adj[key].count_ones();
        let key_bal = (chosen_pos[key].distance(van_pos) - chosen_pos[key].distance(dom_pos)).abs();
        let mut j = i;
        while j > 0 {
            let prev = internal_nodes[j - 1];
            let prev_deg = chosen_adj[prev].count_ones();
            let prev_bal =
                (chosen_pos[prev].distance(van_pos) - chosen_pos[prev].distance(dom_pos)).abs();
            let key_better = key_deg > prev_deg || (key_deg == prev_deg && key_bal < prev_bal);
            if key_better {
                internal_nodes[j] = prev;
                j -= 1;
            } else {
                break;
            }
        }
        internal_nodes[j] = key;
    }

    let mut tiers = [PlanetTier::Frontier; MAX_PLANETS];
    tiers[van_home] = PlanetTier::Homeworld;
    tiers[dom_home] = PlanetTier::Homeworld;
    for &idx in internal_nodes.iter().take(core_count) {
        tiers[idx] = PlanetTier::Core;
    }

    // Round-robin Biome deck deal (all 5 BiomeIds before repeating)
    let mut biomes = [BiomeId::RedCanyon; MAX_PLANETS];
    let mut biome_deck = BiomeId::ALL;
    for (i, slot) in biomes.iter_mut().take(n).enumerate() {
        let deck_idx = i % BiomeId::ALL.len();
        if deck_idx == 0 {
            shuffle_slice(&mut biome_deck, &mut det_rng);
        }
        *slot = biome_deck[deck_idx];
    }

    // Perk deck guarantees per SectorSize (placed on non-Homeworld worlds)
    let mut perks: [Option<PlanetPerk>; MAX_PLANETS] = [None; MAX_PLANETS];
    assign_perks(
        size,
        &internal_nodes[..internal_len],
        &chosen_pos,
        van_pos,
        dom_pos,
        &mut det_rng,
        &mut perks,
    );

    // Compute exact site counts & ratios:
    // S = 2*2 + 2*core_count + frontier_count = N + 2 + core_count >= 8
    let frontier_count = n - 2 - core_count;
    let total_sites = n + 2 + core_count;
    let max_indoor = total_sites / 4; // floor(S * 0.25), always >= 2
    let extra_indoor_cap = max_indoor.saturating_sub(2).min(core_count);
    let extra_indoor = if extra_indoor_cap == 0 {
        0
    } else {
        det_rng.range_usize(0, extra_indoor_cap + 1)
    };

    // Outdoor sites: 15..=25% of total_sites (assigned on Frontier worlds)
    let min_outdoor = (total_sites * 15).div_ceil(100);
    let max_outdoor = (total_sites * 25) / 100;
    let lo_out = min_outdoor.min(frontier_count);
    let hi_out = max_outdoor.max(lo_out).min(frontier_count);
    let target_outdoor = det_rng.range_usize(lo_out, hi_out + 1);

    // Shuffle core indices for extra indoor S1 selection, and frontier indices for outdoor selection
    let mut core_order = [0usize; MAX_PLANETS];
    let mut frontier_order = [0usize; MAX_PLANETS];
    core_order[..core_count].copy_from_slice(&internal_nodes[..core_count]);
    frontier_order[..frontier_count].copy_from_slice(&internal_nodes[core_count..internal_len]);
    shuffle_slice(&mut core_order[..core_count], &mut det_rng);
    shuffle_slice(&mut frontier_order[..frontier_count], &mut det_rng);

    let mut core_indoor_mask = 0u32;
    for &idx in core_order.iter().take(extra_indoor) {
        core_indoor_mask |= 1u32 << idx;
    }
    let mut frontier_outdoor_mask = 0u32;
    for &idx in frontier_order.iter().take(target_outdoor) {
        frontier_outdoor_mask |= 1u32 << idx;
    }

    // Populate planet metadata, silhouettes, names, and sites
    for i in 0..n {
        let tier = tiers[i];
        let biome = biomes[i];
        let radius_m = match tier {
            PlanetTier::Homeworld => det_rng.range_f32(185.0, 210.0),
            PlanetTier::Core => det_rng.range_f32(138.0, 180.0),
            PlanetTier::Frontier => det_rng.range_f32(95.0, 135.0),
        };
        let mood = roll_lighting_mood(biome, &mut det_rng);
        let has_ring = det_rng.next_bool(0.30);
        let ring_is_cryo = biome == BiomeId::CryoTundra
            || (biome != BiomeId::VolcanicAsh && det_rng.next_bool(0.45));
        let asteroid_belt_count = det_rng.range_usize(0, 19) as u8;
        let tint_jitter = [
            det_rng.range_f32(0.88, 1.12),
            det_rng.range_f32(0.88, 1.12),
            det_rng.range_f32(0.88, 1.12),
        ];

        let start_root = det_rng.range_usize(0, PLANET_ROOTS.len());
        let start_ep = det_rng.range_usize(0, PLANET_EPITHETS.len());
        let (name_buf, name_len) =
            pick_unique_planet_name(&galaxy.planets, i, start_root, start_ep);

        let site_count = match tier {
            PlanetTier::Homeworld | PlanetTier::Core => 2u8,
            PlanetTier::Frontier => 1u8,
        };

        galaxy.planets[i] = PlanetNode {
            id: i as u8,
            name_buf,
            name_len,
            pos: chosen_pos[i],
            radius_m,
            axial_tilt_rad: det_rng.range_f32(-0.38, 0.38),
            spin_phase: det_rng.range_f32(0.0, TAU),
            has_ring,
            ring_is_cryo,
            asteroid_belt_count,
            tint_jitter,
            biome,
            mood,
            tier,
            perk: perks[i],
            adj_mask: chosen_adj[i],
            site_count,
            sites: [SiteNode::default(); MAX_SITES_PER_PLANET],
        };
    }

    // Assign sites & unique site names across the entire galaxy
    for i in 0..n {
        let tier = galaxy.planets[i].tier;
        let sc = galaxy.planets[i].site_count as usize;
        for s in 0..sc {
            let (role, map_size, city_skyline) = match (tier, s) {
                (PlanetTier::Homeworld, 0) => (SiteRole::CitadelIndoor, MapSize::Medium, false),
                (PlanetTier::Homeworld, _) => (SiteRole::CityMixed, MapSize::Large, true),
                (PlanetTier::Core, 0) => {
                    let sz = if det_rng.next_bool(0.45) {
                        MapSize::Large
                    } else {
                        MapSize::Medium
                    };
                    (SiteRole::CityMixed, sz, true)
                }
                (PlanetTier::Core, _) => {
                    if (core_indoor_mask & (1u32 << i)) != 0 {
                        let sz = if det_rng.next_bool(0.5) {
                            MapSize::Medium
                        } else {
                            MapSize::Small
                        };
                        (SiteRole::CitadelIndoor, sz, false)
                    } else {
                        (SiteRole::CityMixed, MapSize::Medium, true)
                    }
                }
                (PlanetTier::Frontier, _) => {
                    if (frontier_outdoor_mask & (1u32 << i)) != 0 {
                        let sz = if det_rng.next_bool(0.6) {
                            MapSize::Medium
                        } else {
                            MapSize::Small
                        };
                        (SiteRole::FrontierOutdoor, sz, false)
                    } else {
                        let sz = if det_rng.next_bool(0.5) {
                            MapSize::Medium
                        } else {
                            MapSize::Small
                        };
                        (SiteRole::CityMixed, sz, true)
                    }
                }
            };

            let start_pre = det_rng.range_usize(0, 12);
            let start_suf = det_rng.range_usize(0, 12);
            let (s_buf, s_len) =
                pick_unique_site_name(&galaxy.planets, n, role, start_pre, start_suf);
            let battle_seed = mix_u64(
                seed ^ ((i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                    ^ ((s as u64 + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9)),
            );
            let archetype_hint = MapArchetype::ALL[det_rng.range_usize(0, MapArchetype::ALL.len())];
            let layout_hint =
                IndoorLayoutKind::ALL[det_rng.range_usize(0, IndoorLayoutKind::ALL.len())];

            galaxy.planets[i].sites[s] = SiteNode {
                name_buf: s_buf,
                name_len: s_len,
                role,
                density: role.density(),
                map_size,
                city_skyline,
                battle_seed,
                archetype_hint,
                layout_hint,
            };
        }
    }

    galaxy
}

#[inline]
fn roll_lighting_mood(biome: BiomeId, rng: &mut Rng) -> LightingMood {
    let r = rng.next_f32();
    match biome {
        BiomeId::DuskSaltFlat => {
            if r < 0.25 {
                LightingMood::Day
            } else if r < 0.72 {
                LightingMood::Dusk
            } else {
                LightingMood::Night
            }
        }
        BiomeId::VolcanicAsh => {
            if r < 0.30 {
                LightingMood::Day
            } else if r < 0.65 {
                LightingMood::Dusk
            } else {
                LightingMood::Night
            }
        }
        _ => {
            if r < 0.52 {
                LightingMood::Day
            } else if r < 0.80 {
                LightingMood::Dusk
            } else {
                LightingMood::Night
            }
        }
    }
}

#[inline(never)]
fn assign_perks(
    size: SectorSize,
    internal_nodes: &[usize],
    pos: &[Vec3; MAX_PLANETS],
    van_pos: Vec3,
    dom_pos: Vec3,
    rng: &mut Rng,
    perks: &mut [Option<PlanetPerk>; MAX_PLANETS],
) {
    if internal_nodes.is_empty() {
        return;
    }
    let mut order = [0usize; MAX_PLANETS];
    let len = internal_nodes.len().min(MAX_PLANETS);
    order[..len].copy_from_slice(&internal_nodes[..len]);
    shuffle_slice(&mut order[..len], rng);

    match size {
        SectorSize::Small => {
            let third = match rng.range_usize(0, 3) {
                0 => PlanetPerk::Refinery,
                1 => PlanetPerk::SpecOpsAcademy,
                _ => PlanetPerk::SensorRelay,
            };
            let required = [PlanetPerk::Shipyard, PlanetPerk::Munitions, third];
            for (k, &perk) in required.iter().enumerate() {
                if k < len {
                    perks[order[k]] = Some(perk);
                }
            }
            for &idx in order.iter().take(len).skip(required.len()) {
                if rng.next_bool(0.55) {
                    perks[idx] = Some(PlanetPerk::ALL[rng.range_usize(1, PlanetPerk::ALL.len())]);
                }
            }
        }
        SectorSize::Medium => {
            for (k, &perk) in PlanetPerk::ALL.iter().enumerate() {
                if k < len {
                    perks[order[k]] = Some(perk);
                }
            }
            for &idx in order.iter().take(len).skip(PlanetPerk::ALL.len()) {
                if rng.next_bool(0.45) {
                    perks[idx] = Some(PlanetPerk::ALL[rng.range_usize(1, PlanetPerk::ALL.len())]);
                }
            }
        }
        SectorSize::Large => {
            // Guarantee 2 Shipyards: 1 in Vanguard sector half, 1 in Dominion sector half
            let mut van_shipyard: Option<usize> = None;
            let mut dom_shipyard: Option<usize> = None;
            for &idx in order.iter().take(len) {
                let d_van = pos[idx].distance_squared(van_pos);
                let d_dom = pos[idx].distance_squared(dom_pos);
                if d_van <= d_dom && van_shipyard.is_none() {
                    van_shipyard = Some(idx);
                } else if d_dom < d_van && dom_shipyard.is_none() {
                    dom_shipyard = Some(idx);
                }
            }
            if let Some(v) = van_shipyard {
                perks[v] = Some(PlanetPerk::Shipyard);
            }
            if let Some(d) = dom_shipyard {
                perks[d] = Some(PlanetPerk::Shipyard);
            }
            // Fallback if all internal nodes somehow fell on one side of the bisector
            let mut sy_count = perks
                .iter()
                .filter(|&&p| p == Some(PlanetPerk::Shipyard))
                .count();
            for &idx in order.iter().take(len) {
                if sy_count >= 2 {
                    break;
                }
                if perks[idx].is_none() {
                    perks[idx] = Some(PlanetPerk::Shipyard);
                    sy_count += 1;
                }
            }

            // Guarantee >= 1 of every remaining perk
            let others = [
                PlanetPerk::Munitions,
                PlanetPerk::Refinery,
                PlanetPerk::SpecOpsAcademy,
                PlanetPerk::SensorRelay,
            ];
            let mut other_idx = 0usize;
            for &idx in order.iter().take(len) {
                if perks[idx].is_some() {
                    continue;
                }
                if other_idx < others.len() {
                    perks[idx] = Some(others[other_idx]);
                    other_idx += 1;
                } else if rng.next_bool(0.45) {
                    perks[idx] = Some(others[rng.range_usize(0, others.len())]);
                }
            }
        }
    }
}
