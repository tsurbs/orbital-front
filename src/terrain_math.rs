use crate::campaign::galaxy::LightingMood;
use crate::math::{PI, Rng, TAU, Vec2, Vec3, clamp, lerp, smoothstep};
use crate::types::Faction;

/// Maximum Command Posts supported per battlefield (`3..=9`, labeled `A..I`).
pub const MAX_CPS: usize = 9;
/// Minimum Command Posts supported per battlefield.
pub const MIN_CPS: usize = 3;
/// Maximum corridor links connecting Command Posts (`MST + flanking loops`).
pub const MAX_CORRIDORS: usize = 14;

/// Half-extent of the active ground battlefield (`2400m x 2400m`).
pub const BATTLEFIELD_HALF_EXTENT: f32 = 1200.0;
/// Outer radius of the sculpted terrain apron curving toward the planet horizon.
pub const TERRAIN_OUTER_RADIUS: f32 = 5600.0;
/// Default altitude band of the volumetric cloud deck.
pub const CLOUD_DECK_MIN_Y: f32 = 900.0;
pub const CLOUD_DECK_MAX_Y: f32 = 1700.0;
/// Altitude where low orbit begins and orbital cruisers patrol.
pub const ORBIT_START_Y: f32 = 3000.0;
pub const CRUISER_ALTITUDE_Y: f32 = 3600.0;
pub const ORBIT_CEILING_Y: f32 = 5500.0;

const SALT_META: u64 = 0x4D41_505F_4D45_5441;
const SALT_TERRAIN: u64 = 0x4D41_505F_5445_5252;
const SALT_OBJECTIVES: u64 = 0x4D41_505F_4F42_4A53;
const SALT_ORBIT: u64 = 0x4D41_505F_4F52_4254;
const SALT_WEATHER: u64 = 0x4D41_505F_5754_4852;
const SALT_PERLIN: u64 = 0x4D41_505F_5045_524C;
const SALT_RIVER: u64 = 0x5249_5645_525F_3031;
const SALT_ISLAND: u64 = 0x4953_4C41_4E44_3032;

/// 16 unit gradient directions for artifact-free deterministic 2D gradient Perlin noise.
const GRAD2_TABLE: [(f32, f32); 16] = [
    (1.0, 0.0),
    (0.923_879_5, 0.382_683_43),
    (0.707_106_77, 0.707_106_77),
    (0.382_683_43, 0.923_879_5),
    (0.0, 1.0),
    (-0.382_683_43, 0.923_879_5),
    (-0.707_106_77, 0.707_106_77),
    (-0.923_879_5, 0.382_683_43),
    (-1.0, 0.0),
    (-0.923_879_5, -0.382_683_43),
    (-0.707_106_77, -0.707_106_77),
    (-0.382_683_43, -0.923_879_5),
    (0.0, -1.0),
    (0.382_683_43, -0.923_879_5),
    (0.707_106_77, -0.707_106_77),
    (0.923_879_5, -0.382_683_43),
];

#[inline]
fn hash_lattice_2d(ix: i32, iz: i32, seed: u64) -> usize {
    let mut h = seed
        ^ (ix as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (iz as i64 as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    (h as usize) & 15
}

#[inline]
fn fade_quintic(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Deterministic zero-dependency 2D gradient Perlin noise in `[-1.0, 1.0]`.
/// Shared cleanly across both terrain heightfields and procedural foliage/rock placement.
#[inline(never)]
pub fn perlin2d(x: f32, z: f32, seed: u64) -> f32 {
    let xi = x.floor() as i32;
    let zi = z.floor() as i32;
    let fx = x - (xi as f32);
    let fz = z - (zi as f32);
    let u = fade_quintic(fx);
    let v = fade_quintic(fz);

    let g00 = GRAD2_TABLE[hash_lattice_2d(xi, zi, seed)];
    let g10 = GRAD2_TABLE[hash_lattice_2d(xi + 1, zi, seed)];
    let g01 = GRAD2_TABLE[hash_lattice_2d(xi, zi + 1, seed)];
    let g11 = GRAD2_TABLE[hash_lattice_2d(xi + 1, zi + 1, seed)];

    let n00 = g00.0 * fx + g00.1 * fz;
    let n10 = g10.0 * (fx - 1.0) + g10.1 * fz;
    let n01 = g01.0 * fx + g01.1 * (fz - 1.0);
    let n11 = g11.0 * (fx - 1.0) + g11.1 * (fz - 1.0);

    let nx0 = lerp(n00, n10, u);
    let nx1 = lerp(n01, n11, u);
    clamp(lerp(nx0, nx1, v) * core::f32::consts::SQRT_2, -1.0, 1.0)
}

/// Domain-rotated 2D fractal Brownian motion (`fbm2d`) in `[-1.0, 1.0]`.
#[inline(never)]
pub fn fbm2d(x: f32, z: f32, seed: u64, octaves: u8) -> f32 {
    let octs = octaves.clamp(1, 6);
    let mut sum = 0.0f32;
    let mut amp = 0.5f32;
    let mut norm = 0.0f32;
    let mut px = x;
    let mut pz = z;

    for i in 0..octs {
        let oct_seed = seed.wrapping_add((i as u64).wrapping_mul(0x517C_C1B7_2722_0A95));
        sum += perlin2d(px, pz, oct_seed) * amp;
        norm += amp;
        let nx = (0.8 * px - 0.6 * pz) * 2.04 + 19.3;
        let nz = (0.6 * px + 0.8 * pz) * 2.04 - 11.7;
        px = nx;
        pz = nz;
        amp *= 0.5;
    }
    if norm > 1e-6 {
        clamp(sum / norm, -1.0, 1.0)
    } else {
        0.0
    }
}

/// Domain-rotated 2D ridged-multifractal Perlin noise in `[0.0, 1.0]` for sharp geological crests.
#[inline(never)]
pub fn ridged_fbm2d(x: f32, z: f32, seed: u64, octaves: u8) -> f32 {
    let octs = octaves.clamp(1, 5);
    let mut sum = 0.0f32;
    let mut amp = 0.56f32;
    let mut norm = 0.0f32;
    let mut px = x;
    let mut pz = z;

    for i in 0..octs {
        let oct_seed = seed.wrapping_add((i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let r = 1.0 - perlin2d(px, pz, oct_seed).abs();
        sum += r * r * amp;
        norm += amp;
        let nx = (0.8 * px - 0.6 * pz) * 2.03 + 13.7;
        let nz = (0.6 * px + 0.8 * pz) * 2.03 - 7.9;
        px = nx;
        pz = nz;
        amp *= 0.52;
    }
    if norm > 1e-6 {
        clamp(sum / norm, 0.0, 1.0)
    } else {
        0.0
    }
}

/// Outdoor planetary surface liquid regime (rivers, oceans, glacial lakes, or molten lava).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum LiquidKind {
    #[default]
    None = 0,
    Water = 1,
    IceWater = 2,
    Lava = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum MapArchetype {
    #[default]
    CanyonCitadel = 0,
    CalderaBasin = 1,
    TwinRidges = 2,
    Archipelago = 3,
    MountainPass = 4,
}

#[inline(never)]
fn match_cli_table(s: &str, pairs: &[(&str, u8)]) -> Option<u8> {
    for &(k, v) in pairs {
        if s.eq_ignore_ascii_case(k) {
            return Some(v);
        }
    }
    None
}

impl MapArchetype {
    pub const ALL: [Self; 5] = [
        Self::CanyonCitadel,
        Self::CalderaBasin,
        Self::TwinRidges,
        Self::Archipelago,
        Self::MountainPass,
    ];

    pub const OUTDOOR: [Self; 5] = Self::ALL;

    #[inline]
    pub const fn label(self) -> &'static str {
        const LABELS: [&str; 5] = [
            "CANYON CITADEL",
            "CALDERA BASIN",
            "TWIN RIDGES",
            "MESA ARCHIPELAGO",
            "MOUNTAIN PASS",
        ];
        LABELS[self as usize]
    }

    #[inline]
    pub const fn cli_key(self) -> &'static str {
        const KEYS: [&str; 5] = ["canyon", "caldera", "ridges", "archipelago", "pass"];
        KEYS[self as usize]
    }

    #[inline]
    pub const fn next(self) -> Self {
        Self::ALL[((self as usize) + 1) % Self::ALL.len()]
    }

    pub fn from_cli(s: &str) -> Option<Self> {
        const PAIRS: [(&str, u8); 10] = [
            ("canyon", 0),
            ("citadel", 0),
            ("caldera", 1),
            ("basin", 1),
            ("ridges", 2),
            ("twin", 2),
            ("archipelago", 3),
            ("mesa", 3),
            ("pass", 4),
            ("mountain", 4),
        ];
        match_cli_table(s, &PAIRS).map(|i| Self::ALL[i as usize])
    }

    pub fn from_cli_str(s: &str) -> Option<Self> {
        Self::from_cli(s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum BiomeId {
    #[default]
    RedCanyon = 0,
    CryoTundra = 1,
    VolcanicAsh = 2,
    VerdantHigh = 3,
    DuskSaltFlat = 4,
}

impl BiomeId {
    pub const ALL: [Self; 5] = [
        Self::RedCanyon,
        Self::CryoTundra,
        Self::VolcanicAsh,
        Self::VerdantHigh,
        Self::DuskSaltFlat,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        const LABELS: [&str; 5] = [
            "RED CANYON",
            "CRYO TUNDRA",
            "VOLCANIC ASH",
            "VERDANT HIGHLANDS",
            "DUSK SALT FLATS",
        ];
        LABELS[self as usize]
    }

    #[inline]
    pub const fn cli_key(self) -> &'static str {
        const KEYS: [&str; 5] = ["canyon", "cryo", "volcanic", "highland", "dusk"];
        KEYS[self as usize]
    }

    #[inline]
    pub const fn next(self) -> Self {
        Self::ALL[((self as usize) + 1) % Self::ALL.len()]
    }

    #[inline]
    pub const fn def(self) -> &'static BiomeDef {
        &BIOMES[self as usize]
    }

    pub fn from_cli(s: &str) -> Option<Self> {
        const PAIRS: [(&str, u8); 13] = [
            ("canyon", 0),
            ("red", 0),
            ("cryo", 1),
            ("tundra", 1),
            ("ice", 1),
            ("volcanic", 2),
            ("ash", 2),
            ("lava", 2),
            ("highland", 3),
            ("verdant", 3),
            ("forest", 3),
            ("dusk", 4),
            ("salt", 4),
        ];
        match_cli_table(s, &PAIRS).map(|i| Self::ALL[i as usize])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum SymmetryMode {
    #[default]
    Rotational180 = 0,
    MirrorAxis = 1,
    Asymmetric = 2,
}

impl SymmetryMode {
    pub fn from_cli(s: &str) -> Option<Self> {
        const PAIRS: [(&str, u8); 5] = [
            ("rotational", 0),
            ("180", 0),
            ("mirror", 1),
            ("asymmetric", 2),
            ("asym", 2),
        ];
        const MODES: [SymmetryMode; 3] = [
            SymmetryMode::Rotational180,
            SymmetryMode::MirrorAxis,
            SymmetryMode::Asymmetric,
        ];
        match_cli_table(s, &PAIRS).map(|i| MODES[i as usize])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum WeatherKind {
    #[default]
    Clear = 0,
    Rainstorm = 1,
    Blizzard = 2,
    Sandstorm = 3,
    Ashfall = 4,
}

impl WeatherKind {
    pub const ALL: [Self; 5] = [
        Self::Clear,
        Self::Rainstorm,
        Self::Blizzard,
        Self::Sandstorm,
        Self::Ashfall,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        const LABELS: [&str; 5] = [
            "CLEAR SKIES",
            "MONSOON STORM",
            "CRYO BLIZZARD",
            "DUST STORM",
            "VOLCANIC ASHFALL",
        ];
        LABELS[self as usize]
    }

    #[inline]
    pub const fn cli_key(self) -> &'static str {
        const KEYS: [&str; 5] = ["clear", "rain", "snow", "sand", "ash"];
        KEYS[self as usize]
    }

    #[inline]
    pub const fn next(self) -> Self {
        Self::ALL[((self as usize) + 1) % Self::ALL.len()]
    }

    pub fn from_cli(s: &str) -> Option<Self> {
        const PAIRS: [(&str, u8); 12] = [
            ("clear", 0),
            ("calm", 0),
            ("rain", 1),
            ("storm", 1),
            ("monsoon", 1),
            ("snow", 2),
            ("blizzard", 2),
            ("sand", 3),
            ("dust", 3),
            ("sandstorm", 3),
            ("ash", 4),
            ("ashfall", 4),
        ];
        match_cli_table(s, &PAIRS).map(|i| Self::ALL[i as usize])
    }

    /// Deterministically picks a biome-authentic weather regime from `rng`.
    pub fn roll_for_biome(biome: BiomeId, rng: &mut Rng) -> Self {
        const POOLS: [[WeatherKind; 5]; 5] = [
            // RedCanyon
            [
                WeatherKind::Sandstorm,
                WeatherKind::Sandstorm,
                WeatherKind::Clear,
                WeatherKind::Rainstorm,
                WeatherKind::Clear,
            ],
            // CryoTundra
            [
                WeatherKind::Blizzard,
                WeatherKind::Blizzard,
                WeatherKind::Blizzard,
                WeatherKind::Clear,
                WeatherKind::Clear,
            ],
            // VolcanicAsh
            [
                WeatherKind::Ashfall,
                WeatherKind::Ashfall,
                WeatherKind::Ashfall,
                WeatherKind::Sandstorm,
                WeatherKind::Clear,
            ],
            // VerdantHigh
            [
                WeatherKind::Rainstorm,
                WeatherKind::Rainstorm,
                WeatherKind::Rainstorm,
                WeatherKind::Clear,
                WeatherKind::Clear,
            ],
            // DuskSaltFlat
            [
                WeatherKind::Sandstorm,
                WeatherKind::Rainstorm,
                WeatherKind::Clear,
                WeatherKind::Blizzard,
                WeatherKind::Sandstorm,
            ],
        ];
        POOLS[biome as usize][rng.range_usize(0, 5)]
    }
}

/// Unified 3-mode density system (`Outdoor` open-field / `Mixed` structures / `Indoor` base).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum BuildingDensity {
    Outdoor = 0,
    #[default]
    Mixed = 1,
    Indoor = 2,
}

impl BuildingDensity {
    pub const ALL: [Self; 3] = [Self::Outdoor, Self::Mixed, Self::Indoor];

    #[inline]
    pub const fn label(self) -> &'static str {
        const LABELS: [&str; 3] = ["OUTDOOR", "MIXED", "INDOOR"];
        LABELS[self as usize]
    }

    #[inline]
    pub const fn cli_key(self) -> &'static str {
        const KEYS: [&str; 3] = ["outdoor", "mixed", "indoor"];
        KEYS[self as usize]
    }

    #[inline]
    pub const fn next(self) -> Self {
        Self::ALL[((self as usize) + 1) % Self::ALL.len()]
    }

    #[inline]
    pub const fn is_indoor(self) -> bool {
        matches!(self, Self::Indoor)
    }

    pub fn from_cli_str(s: &str) -> Option<Self> {
        const PAIRS: [(&str, u8); 19] = [
            ("outdoor", 0),
            ("open", 0),
            ("sparse", 0),
            ("low", 0),
            ("field", 0),
            ("mixed", 1),
            ("normal", 1),
            ("standard", 1),
            ("default", 1),
            ("medium", 1),
            ("hybrid", 1),
            ("indoor", 2),
            ("base", 2),
            ("interior", 2),
            ("indoor-base", 2),
            ("dense", 2),
            ("urban", 2),
            ("cqc", 2),
            ("city", 2),
        ];
        match_cli_table(s, &PAIRS).map(|i| Self::ALL[i as usize])
    }
}

/// Unified battlefield scale applied across both outdoor/mixed terrain and indoor base floorplans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum MapSize {
    Small = 0,
    #[default]
    Medium = 1,
    Large = 2,
}

impl MapSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    #[inline]
    pub const fn label(self) -> &'static str {
        const LABELS: [&str; 3] = ["SMALL", "MEDIUM", "LARGE"];
        LABELS[self as usize]
    }

    #[inline]
    pub const fn cli_key(self) -> &'static str {
        const KEYS: [&str; 3] = ["small", "medium", "large"];
        KEYS[self as usize]
    }

    #[inline]
    pub const fn next(self) -> Self {
        Self::ALL[((self as usize) + 1) % Self::ALL.len()]
    }

    /// Playable outdoor radius multiplier (`0.66x` Small, `1.00x` Medium, `1.48x` Large).
    #[inline]
    pub const fn outdoor_scale(self) -> f32 {
        const SCALES: [f32; 3] = [0.66, 1.00, 1.48];
        SCALES[self as usize]
    }

    /// Inclusive `(min_cps, max_cps)` rolled when `--cps` is not explicitly overridden.
    #[inline]
    pub const fn default_cp_range(self) -> (usize, usize) {
        match self {
            Self::Small => (3, 4),
            Self::Medium => (4, 6),
            Self::Large => (5, 8),
        }
    }

    /// Indoor procedural floorplan grid dimensions `(grid_w, grid_h)` in `12m` cells.
    #[inline]
    pub const fn indoor_dims(self) -> (usize, usize) {
        match self {
            Self::Small => (13, 15),
            Self::Medium => (15, 19),
            Self::Large => (19, 23),
        }
    }

    pub fn from_cli_str(s: &str) -> Option<Self> {
        const PAIRS: [(&str, u8); 14] = [
            ("s", 0),
            ("small", 0),
            ("sm", 0),
            ("compact", 0),
            ("m", 1),
            ("med", 1),
            ("medium", 1),
            ("std", 1),
            ("standard", 1),
            ("default", 1),
            ("l", 2),
            ("lg", 2),
            ("large", 2),
            ("big", 2),
        ];
        match_cli_table(s, &PAIRS).map(|i| Self::ALL[i as usize])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum IndoorLayoutKind {
    #[default]
    RingComplex = 0,
    TwinAtriums = 1,
    ThreeLaneDeck = 2,
    ResearchLabyrinth = 3,
    DiagonalStronghold = 4,
    ReactorHub = 5,
}

impl IndoorLayoutKind {
    pub const ALL: [Self; 6] = [
        Self::RingComplex,
        Self::TwinAtriums,
        Self::ThreeLaneDeck,
        Self::ResearchLabyrinth,
        Self::DiagonalStronghold,
        Self::ReactorHub,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        const LABELS: [&str; 6] = [
            "RING COMPLEX",
            "TWIN ATRIUMS",
            "THREE-LANE DECK",
            "RESEARCH LAB",
            "DIAGONAL DECK",
            "REACTOR HUB",
        ];
        LABELS[self as usize]
    }

    #[inline]
    pub const fn cli_key(self) -> &'static str {
        const KEYS: [&str; 6] = ["ring", "twins", "lanes", "labyrinth", "diagonal", "hub"];
        KEYS[self as usize]
    }

    #[inline]
    pub const fn next(self) -> Self {
        Self::ALL[((self as usize) + 1) % Self::ALL.len()]
    }

    pub fn from_cli_str(s: &str) -> Option<Self> {
        const PAIRS: [(&str, u8); 15] = [
            ("ring", 0),
            ("ring-complex", 0),
            ("twins", 1),
            ("twin", 1),
            ("twin-atriums", 1),
            ("lanes", 2),
            ("three-lane", 2),
            ("deck", 2),
            ("labyrinth", 3),
            ("lab", 3),
            ("research", 3),
            ("diagonal", 4),
            ("stronghold", 4),
            ("hub", 5),
            ("reactor", 5),
        ];
        match_cli_table(s, &PAIRS).map(|i| Self::ALL[i as usize])
    }
}

/// Seed-rolled initial Command Post territory regime ("more / fewer blank to start").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum OwnershipRegime {
    /// 1 Vanguard, 1 Dominion, `N - 2` blank/neutral (massive opening scramble!).
    FrontierScramble = 0,
    /// 2 Vanguard, 2 Dominion, `N - 4` blank/neutral (when `N >= 5`).
    #[default]
    ContestedFrontline = 1,
    /// `floor(N/2)` Vanguard, `floor(N/2)` Dominion, `0` or `1` blank/neutral.
    EntrenchedWar = 2,
    /// Forward skirmish leaving 1–2 neutral pockets (`>= 1` per faction).
    OffsetSkirmish = 3,
}

impl OwnershipRegime {
    pub const ALL: [Self; 4] = [
        Self::FrontierScramble,
        Self::ContestedFrontline,
        Self::EntrenchedWar,
        Self::OffsetSkirmish,
    ];

    /// Assigns starting ownership for `cp_count` (`3..=MAX_CPS`) CPs sorted Vanguard->Dominion.
    /// Always guarantees `out[0] == Vanguard` and `out[cp_count - 1] == Dominion`.
    #[inline(never)]
    pub fn assign(self, cp_count: usize, rng: &mut Rng, out: &mut [Faction; MAX_CPS]) {
        out.fill(Faction::Neutral);
        let n = cp_count.clamp(MIN_CPS, MAX_CPS);
        let (van_n, dom_n) = match self {
            Self::FrontierScramble => (1, 1),
            Self::ContestedFrontline => {
                if n >= 5 {
                    (2, 2)
                } else {
                    (1, 1)
                }
            }
            Self::EntrenchedWar => (n / 2, n / 2),
            Self::OffsetSkirmish => {
                if n >= 6 {
                    let neutral = if rng.next_bool(0.5) { 2 } else { 1 };
                    let rem = n - neutral;
                    let half = rem / 2;
                    if rem % 2 == 1 {
                        if rng.next_bool(0.5) {
                            (half + 1, half)
                        } else {
                            (half, half + 1)
                        }
                    } else {
                        (half, half)
                    }
                } else {
                    (1, 1)
                }
            }
        };
        let van_n = van_n.max(1).min(n - 1);
        let dom_n = dom_n.max(1).min(n - van_n);
        for slot in out.iter_mut().take(van_n) {
            *slot = Faction::Vanguard;
        }
        for slot in out.iter_mut().take(n).skip(n - dom_n) {
            *slot = Faction::Dominion;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MapOverrides {
    pub biome: Option<BiomeId>,
    pub archetype: Option<MapArchetype>,
    pub symmetry: Option<SymmetryMode>,
    pub weather: Option<WeatherKind>,
    pub building_density: Option<BuildingDensity>,
    pub map_size: Option<MapSize>,
    pub cp_count: Option<usize>,
    pub indoor_layout: Option<IndoorLayoutKind>,
    pub ownership_regime: Option<OwnershipRegime>,
    pub player_faction: Option<Faction>,
    pub city_skyline: bool,
    pub lighting_mood: Option<LightingMood>,
}

/// Compact data-driven visual palette & atmospheric recipe for one planetary biome.
#[derive(Debug, Clone, Copy)]
pub struct BiomeDef {
    pub dust: [f32; 3],
    pub rock: [f32; 3],
    pub highland: [f32; 3],
    pub concrete: [f32; 3],
    pub boulder: [f32; 3],
    pub sun_color: [f32; 3],
    pub sun_elev_range: [f32; 2],
    /// Linear zenith RGB + `w` fog density multiplier.
    pub sky_zenith: [f32; 4],
    /// Linear horizon RGB + `w` strata mode (`>= 0.8` = volcanic ember fissures).
    pub sky_horizon: [f32; 4],
    /// sRGB apron/polar-cap match RGB + `w` terrain roughness delta.
    pub ground_pole: [f32; 4],
    /// Linear deep ocean/magma-sea RGB on `PlanetSphere` + `w` land threshold.
    pub planet_ocean: [f32; 4],
    pub cloud_color: [f32; 3],
    pub cloud_alt: [f32; 2],
    pub planet_mid: [f32; 3],
    pub planet_high: [f32; 3],
}

pub const BIOMES: [BiomeDef; 5] = [
    // 0: Red Canyon (sunlit sandstone ochre, terracotta cliffs, warm cobalt-to-amber sky)
    BiomeDef {
        dust: [0.76, 0.56, 0.40],
        rock: [0.52, 0.34, 0.25],
        highland: [0.30, 0.29, 0.32],
        concrete: [0.44, 0.47, 0.52],
        boulder: [0.50, 0.35, 0.27],
        sun_color: [1.0, 0.94, 0.84],
        sun_elev_range: [0.64, 0.84],
        sky_zenith: [0.010, 0.088, 0.44, 1.00],
        sky_horizon: [0.16, 0.34, 0.62, 0.00],
        ground_pole: [0.72, 0.52, 0.36, 0.00],
        planet_ocean: [0.005, 0.028, 0.125, 0.43],
        cloud_color: [0.99, 0.98, 0.96],
        cloud_alt: [900.0, 1700.0],
        planet_mid: [0.54, 0.34, 0.24],
        planet_high: [0.82, 0.64, 0.48],
    },
    // 1: Cryo Tundra (wind-swept alpine snow, glacier blue-slate rock, crisp pale sun)
    BiomeDef {
        dust: [0.82, 0.87, 0.93],
        rock: [0.34, 0.44, 0.57],
        highland: [0.66, 0.77, 0.89],
        concrete: [0.43, 0.49, 0.57],
        boulder: [0.46, 0.56, 0.69],
        sun_color: [0.93, 0.97, 1.0],
        sun_elev_range: [0.48, 0.68],
        sky_zenith: [0.008, 0.068, 0.35, 1.12],
        sky_horizon: [0.24, 0.43, 0.66, 0.15],
        ground_pole: [0.79, 0.85, 0.92, -0.14],
        planet_ocean: [0.008, 0.052, 0.175, 0.37],
        cloud_color: [0.94, 0.97, 1.0],
        cloud_alt: [820.0, 1540.0],
        planet_mid: [0.44, 0.56, 0.70],
        planet_high: [0.88, 0.93, 0.97],
    },
    // 2: Volcanic Ash (obsidian basalt flats, glowing ember rift cliffs, smoky amber haze)
    BiomeDef {
        dust: [0.25, 0.22, 0.23],
        rock: [0.16, 0.13, 0.14],
        highland: [0.31, 0.23, 0.20],
        concrete: [0.35, 0.36, 0.39],
        boulder: [0.21, 0.18, 0.19],
        sun_color: [1.0, 0.68, 0.40],
        sun_elev_range: [0.36, 0.54],
        sky_zenith: [0.026, 0.015, 0.068, 1.28],
        sky_horizon: [0.44, 0.14, 0.048, 1.00],
        ground_pole: [0.25, 0.20, 0.19, 0.04],
        planet_ocean: [0.36, 0.055, 0.008, 0.47],
        cloud_color: [0.74, 0.62, 0.58],
        cloud_alt: [1000.0, 1800.0],
        planet_mid: [0.28, 0.17, 0.14],
        planet_high: [0.46, 0.28, 0.20],
    },
    // 3: Verdant Highlands (mossy meadow flats, limestone cliffs, golden-hour azure sky)
    BiomeDef {
        dust: [0.38, 0.54, 0.31],
        rock: [0.48, 0.46, 0.42],
        highland: [0.32, 0.37, 0.35],
        concrete: [0.48, 0.50, 0.53],
        boulder: [0.44, 0.45, 0.41],
        sun_color: [1.0, 0.96, 0.87],
        sun_elev_range: [0.66, 0.88],
        sky_zenith: [0.012, 0.105, 0.48, 0.92],
        sky_horizon: [0.17, 0.41, 0.66, 0.08],
        ground_pole: [0.40, 0.54, 0.33, 0.02],
        planet_ocean: [0.005, 0.046, 0.185, 0.43],
        cloud_color: [1.0, 0.99, 0.98],
        cloud_alt: [940.0, 1740.0],
        planet_mid: [0.24, 0.42, 0.24],
        planet_high: [0.58, 0.62, 0.44],
    },
    // 4: Dusk Salt Flats (pale alkali crust, crimson subsoil cliffs, dramatic low twilight sun)
    BiomeDef {
        dust: [0.80, 0.76, 0.73],
        rock: [0.56, 0.22, 0.20],
        highland: [0.42, 0.25, 0.29],
        concrete: [0.46, 0.45, 0.50],
        boulder: [0.54, 0.30, 0.28],
        sun_color: [1.0, 0.74, 0.52],
        sun_elev_range: [0.28, 0.44],
        sky_zenith: [0.024, 0.036, 0.22, 1.12],
        sky_horizon: [0.52, 0.24, 0.18, 0.35],
        ground_pole: [0.76, 0.70, 0.66, -0.06],
        planet_ocean: [0.014, 0.028, 0.115, 0.42],
        cloud_color: [0.98, 0.83, 0.75],
        cloud_alt: [860.0, 1600.0],
        planet_mid: [0.58, 0.28, 0.24],
        planet_high: [0.84, 0.78, 0.74],
    },
];

const CP_NAMES: [[&str; MAX_CPS]; 5] = [
    [
        "VANGUARD FORWARD BASE",
        "WEST CANYON OUTPOST",
        "REDROCK OVERLOOK",
        "SANDSTONE RELAY",
        "CENTRAL CITADEL",
        "OCHRE BRIDGEHEAD",
        "EAST MESA BATTERY",
        "SCORCHED SPUR",
        "DOMINION GARRISON",
    ],
    [
        "VANGUARD ECHO BASE",
        "FROSTLINE OUTPOST",
        "PERMAFROST RELAY",
        "WHITEWATER CREST",
        "GLACIER CORE",
        "CRYO RIDGE",
        "ICEWALL BATTERY",
        "SNOWDRIFT PASS",
        "DOMINION CRYO GARRISON",
    ],
    [
        "VANGUARD SMELTER BASE",
        "OBSIDIAN RIDGE",
        "BASALT RELAY",
        "MAGMA VENT",
        "CALDERA REACTOR",
        "ASHEN OVERLOOK",
        "CINDER BATTERY",
        "SLAG OUTPOST",
        "DOMINION FORGE GARRISON",
    ],
    [
        "VANGUARD MEADOW BASE",
        "HIGHLAND WATCH",
        "PINECREST RELAY",
        "BROOKSIDE PASS",
        "EMERALD CITADEL",
        "MOSSY RIDGE",
        "LIMESTONE BATTERY",
        "VALLEY OVERLOOK",
        "DOMINION VALLEY GARRISON",
    ],
    [
        "VANGUARD SALT BASE",
        "CRIMSON SPUR",
        "ALKALI RELAY",
        "TWILIGHT BLUFF",
        "SALTFLAT MONOLITH",
        "MIRAGE BASIN",
        "DUSKLINE BATTERY",
        "REDSAND OUTPOST",
        "DOMINION TRENCH GARRISON",
    ],
];

const PAD_NAMES: [&str; 6] = [
    "VANGUARD PAD ALPHA",
    "VANGUARD PAD BRAVO",
    "FLANK OUTPOST PAD A",
    "FLANK OUTPOST PAD B",
    "DOMINION PAD ALPHA",
    "DOMINION PAD BRAVO",
];

const SECTOR_PREFIXES: [&str; 16] = [
    "KESTREL", "VALKYRIE", "HYPERION", "CORVUS", "SOLARIS", "TALON", "ORION", "APEX", "DRACO",
    "BASTION", "VORTEX", "AEGIS", "NOVA", "ZENITH", "TITAN", "HELIOS",
];

#[derive(Debug, Clone, Copy)]
pub struct CommandPostSpec {
    pub id: usize,
    pub name: &'static str,
    pub x: f32,
    pub z: f32,
    pub target_height: f32,
    pub flat_radius: f32,
    pub initial_faction: Faction,
}

#[derive(Debug, Clone, Copy)]
pub struct LandingPadSpec {
    pub id: usize,
    pub name: &'static str,
    pub x: f32,
    pub z: f32,
    pub target_height: f32,
    pub yaw: f32,
    pub radius: f32,
    pub owner_cp: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct CorridorSpec {
    pub a: Vec2,
    pub b: Vec2,
    pub ha: f32,
    pub hb: f32,
    pub half_width: f32,
    pub skirt: f32,
    pub cp_a: u8,
    pub cp_b: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct NoiseParams {
    pub perlin_seed: u64,
    pub offset_x: f32,
    pub offset_z: f32,
    pub freq_scale: f32,
    pub fbm_amp: f32,
    pub ridge_amp: f32,
    pub meander_freq: f32,
    pub meander_amp: f32,
    pub wall_boost: f32,
    pub terrace_amp: f32,
    pub outer_ring_amp: f32,
    pub strata_phase: f32,
    pub liquid_kind: LiquidKind,
    pub liquid_level: f32,
    pub river_offset: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AsteroidPattern {
    DebrisBelt = 0,
    TwinClusters = 1,
    HighOrbitRing = 2,
}

#[derive(Debug, Clone, Copy)]
pub struct OrbitalSpec {
    pub vanguard_pos: Vec3,
    pub dominion_pos: Vec3,
    pub asteroid_pattern: AsteroidPattern,
    pub cloud_min_y: f32,
    pub cloud_max_y: f32,
}

/// Deterministic, immutable single source of truth for a seeded space-to-ground map.
#[derive(Debug, Clone)]
pub struct MapSpec {
    pub seed: u64,
    pub sector_code: &'static str,
    pub sector_num: u8,
    pub archetype: MapArchetype,
    pub indoor_layout: IndoorLayoutKind,
    pub ownership_regime: OwnershipRegime,
    pub biome: BiomeId,
    pub liquid_kind: LiquidKind,
    pub liquid_level: Option<f32>,
    pub weather: WeatherKind,
    pub building_density: BuildingDensity,
    pub map_size: MapSize,
    pub symmetry: SymmetryMode,
    pub axis_yaw: f32,
    cos_axis: f32,
    sin_axis: f32,
    pub noise: NoiseParams,
    pub command_posts: [CommandPostSpec; MAX_CPS],
    pub cp_count: usize,
    pub landing_pads: [LandingPadSpec; 6],
    pub corridors: [CorridorSpec; MAX_CORRIDORS],
    pub corridor_count: usize,
    pub tank_lanes: [[Vec2; 4]; 2],
    pub hero_focus_xz: Vec2,
    pub orbital: OrbitalSpec,
    pub sun_dir: Vec3,
    pub sun_color: [f32; 3],
    pub player_faction: Faction,
    pub city_skyline: bool,
    pub lighting_mood: Option<LightingMood>,
}

#[inline]
fn seg_closest_t_dist(p: Vec2, a: Vec2, b: Vec2) -> (f32, f32) {
    let ab = b - a;
    let t = clamp((p - a).dot(ab) / ab.length_squared().max(1.0), 0.0, 1.0);
    (t, (p - (a + ab * t)).length())
}

#[inline]
fn relax_cp_pair(cps: &mut [CommandPostSpec; MAX_CPS], ia: usize, ib: usize, max_dh: f32) {
    let dh = cps[ib].target_height - cps[ia].target_height;
    if dh.abs() > max_dh {
        let excess = (dh.abs() - max_dh) * 0.55 * dh.signum();
        cps[ia].target_height += excess;
        cps[ib].target_height -= excess;
    }
}

/// Parses either a decimal `u64` seed or a case-insensitive ASCII string seed via FNV-1a 64-bit.
#[inline(never)]
pub fn parse_seed_str(raw: &str) -> Option<u64> {
    if raw.is_empty() {
        return None;
    }
    if raw.bytes().all(|b| b.is_ascii_digit()) {
        let mut acc: u64 = 0;
        for &b in raw.as_bytes() {
            acc = acc.checked_mul(10)?.checked_add((b - b'0') as u64)?;
        }
        return Some(acc);
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in raw.as_bytes() {
        h ^= b.to_ascii_uppercase() as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(h)
}

impl MapSpec {
    /// Deterministically generates a complete, balanced, guaranteed-navigable `MapSpec`.
    #[inline(never)]
    pub fn generate(seed: u64, overrides: MapOverrides) -> Self {
        let mut rng_meta = Rng::from_seed(seed ^ SALT_META);
        let mut rng_terr = Rng::from_seed(seed ^ SALT_TERRAIN);
        let mut rng_obj = Rng::from_seed(seed ^ SALT_OBJECTIVES);
        let mut rng_orb = Rng::from_seed(seed ^ SALT_ORBIT);
        let mut rng_wth = Rng::from_seed(seed ^ SALT_WEATHER);

        let biome = overrides
            .biome
            .unwrap_or(BiomeId::ALL[rng_meta.range_usize(0, BiomeId::ALL.len())]);
        let archetype = overrides
            .archetype
            .unwrap_or(MapArchetype::ALL[rng_meta.range_usize(0, MapArchetype::ALL.len())]);
        let building_density = overrides.building_density.unwrap_or_default();
        let map_size = overrides.map_size.unwrap_or_default();
        let player_faction = match overrides.player_faction {
            Some(Faction::Dominion) => Faction::Dominion,
            _ => Faction::Vanguard,
        };
        let is_indoor = building_density.is_indoor();
        let weather = overrides.weather.unwrap_or_else(|| {
            if is_indoor {
                WeatherKind::Clear
            } else {
                WeatherKind::roll_for_biome(biome, &mut rng_wth)
            }
        });
        // Random seeds strictly default to 180-degree rotational symmetry for fair Conquest.
        let symmetry = if is_indoor {
            SymmetryMode::Rotational180
        } else {
            overrides.symmetry.unwrap_or(SymmetryMode::Rotational180)
        };

        let sector_code = SECTOR_PREFIXES[rng_meta.range_usize(0, SECTOR_PREFIXES.len())];
        let sector_num = (rng_meta.range_usize(1, 100)) as u8;
        let indoor_layout = overrides
            .indoor_layout
            .unwrap_or(IndoorLayoutKind::ALL[rng_meta.range_usize(0, IndoorLayoutKind::ALL.len())]);
        let ownership_regime = overrides
            .ownership_regime
            .unwrap_or(OwnershipRegime::ALL[rng_meta.range_usize(0, OwnershipRegime::ALL.len())]);
        let cp_names = &CP_NAMES[biome as usize];

        // Vary faction battle axis across N/S, E/W, NW/SE, NE/SW (+ organic jitter) outdoors;
        // axis-aligned for procedural Indoor Base floorplans.
        let axis_yaw = if is_indoor {
            0.0
        } else {
            const AXES: [f32; 8] = [
                0.0,
                PI * 0.25,
                PI * 0.5,
                PI * 0.75,
                PI,
                -PI * 0.75,
                -PI * 0.5,
                -PI * 0.25,
            ];
            let base = AXES[rng_meta.range_usize(0, AXES.len())];
            let a = base + rng_meta.range_f32(-0.34, 0.34);
            if a > PI {
                a - TAU
            } else if a < -PI {
                a + TAU
            } else {
                a
            }
        };
        let (sin_axis, cos_axis) = axis_yaw.sin_cos();

        let bdef = biome.def();
        let sun_az = axis_yaw + rng_meta.range_f32(0.55, 1.35);
        let base_sun_el = rng_meta.range_f32(bdef.sun_elev_range[0], bdef.sun_elev_range[1]);
        let (sun_el, sun_color) = match overrides.lighting_mood {
            None => (base_sun_el, bdef.sun_color),
            Some(LightingMood::Day) => {
                let el = clamp(base_sun_el.max(0.64), 0.64, 0.88);
                let sc = [
                    clamp(lerp(bdef.sun_color[0], 1.0, 0.30), 0.85, 1.0),
                    clamp(lerp(bdef.sun_color[1], 0.96, 0.35), 0.80, 1.0),
                    clamp(lerp(bdef.sun_color[2], 0.88, 0.35), 0.72, 1.0),
                ];
                (el, sc)
            }
            Some(LightingMood::Dusk) => {
                let t = clamp(
                    (base_sun_el - bdef.sun_elev_range[0])
                        / (bdef.sun_elev_range[1] - bdef.sun_elev_range[0]).max(1e-3),
                    0.0,
                    1.0,
                );
                let el = lerp(0.22, 0.34, t);
                let sc = [
                    clamp(lerp(bdef.sun_color[0], 1.0, 0.65), 0.88, 1.0),
                    clamp(lerp(bdef.sun_color[1], 0.62, 0.65), 0.48, 0.78),
                    clamp(lerp(bdef.sun_color[2], 0.38, 0.68), 0.28, 0.56),
                ];
                (el, sc)
            }
            Some(LightingMood::Night) => {
                let t = clamp(
                    (base_sun_el - bdef.sun_elev_range[0])
                        / (bdef.sun_elev_range[1] - bdef.sun_elev_range[0]).max(1e-3),
                    0.0,
                    1.0,
                );
                let el = lerp(0.36, 0.48, t);
                let sc = [
                    clamp(lerp(bdef.sun_color[0] * 0.56, 0.56, 0.65), 0.50, 0.66),
                    clamp(lerp(bdef.sun_color[1] * 0.66, 0.68, 0.65), 0.60, 0.78),
                    clamp(lerp(bdef.sun_color[2] * 0.86, 0.90, 0.65), 0.78, 0.96),
                ];
                (el, sc)
            }
        };
        let (se_s, se_c) = sun_el.sin_cos();
        let sun_dir = Vec3::new(sun_az.cos() * se_c, se_s, sun_az.sin() * se_c).normalize();

        let (liquid_kind, liquid_level) = if is_indoor {
            (LiquidKind::None, None)
        } else {
            let kind = match biome {
                BiomeId::VolcanicAsh => LiquidKind::Lava,
                BiomeId::CryoTundra => LiquidKind::IceWater,
                BiomeId::VerdantHigh => LiquidKind::Water,
                BiomeId::RedCanyon | BiomeId::DuskSaltFlat => {
                    if matches!(
                        archetype,
                        MapArchetype::Archipelago | MapArchetype::CalderaBasin
                    ) || rng_terr.next_bool(0.62)
                    {
                        LiquidKind::Water
                    } else {
                        LiquidKind::None
                    }
                }
            };
            let level = if kind == LiquidKind::None {
                None
            } else {
                Some(match archetype {
                    MapArchetype::Archipelago => rng_terr.range_f32(19.5, 22.0),
                    MapArchetype::CalderaBasin => rng_terr.range_f32(18.5, 21.0),
                    _ => rng_terr.range_f32(17.5, 20.0),
                })
            };
            (kind, level)
        };

        let noise = NoiseParams {
            perlin_seed: seed ^ SALT_PERLIN,
            offset_x: rng_terr.range_f32(-420.0, 420.0),
            offset_z: rng_terr.range_f32(-420.0, 420.0),
            freq_scale: rng_terr.range_f32(0.88, 1.18),
            fbm_amp: rng_terr.range_f32(20.0, 29.0),
            ridge_amp: rng_terr.range_f32(30.0, 44.0),
            meander_freq: rng_terr.range_f32(0.0028, 0.0044),
            meander_amp: rng_terr.range_f32(35.0, 75.0),
            wall_boost: rng_terr.range_f32(0.0, 18.0),
            terrace_amp: if archetype == MapArchetype::MountainPass {
                rng_terr.range_f32(2.6, 4.2)
            } else {
                rng_terr.range_f32(0.0, 1.8)
            },
            outer_ring_amp: rng_terr.range_f32(105.0, 155.0),
            strata_phase: rng_terr.range_f32(0.0, TAU * 4.0),
            liquid_kind,
            liquid_level: liquid_level.unwrap_or(-100.0),
            river_offset: rng_terr.range_f32(-95.0, 95.0),
        };

        // Helper: map-local (u = lateral, v = frontline N->S) to world (x, z)
        let to_world = |u: f32, v: f32| -> Vec2 {
            Vec2::new(u * cos_axis + v * sin_axis, -u * sin_axis + v * cos_axis)
        };

        let mut command_posts = [CommandPostSpec {
            id: 0,
            name: cp_names[0],
            x: 0.0,
            z: 0.0,
            target_height: 24.0,
            flat_radius: 46.0,
            initial_faction: Faction::Neutral,
        }; MAX_CPS];
        let mut corridors = [CorridorSpec {
            a: Vec2::ZERO,
            b: Vec2::X,
            ha: 24.0,
            hb: 24.0,
            half_width: 32.0,
            skirt: 48.0,
            cp_a: 0,
            cp_b: 0,
        }; MAX_CORRIDORS];
        let mut landing_pads = [LandingPadSpec {
            id: 0,
            name: PAD_NAMES[0],
            x: 0.0,
            z: 0.0,
            target_height: 24.0,
            yaw: 0.0,
            radius: 22.0,
            owner_cp: 0,
        }; 6];

        let cp_count: usize;
        let corridor_count: usize;
        let hero_focus_xz: Vec2;
        let scale = map_size.outdoor_scale();
        let home_dist = rng_obj.range_f32(148.0, 170.0) * scale;

        if is_indoor {
            let fp = crate::world::floorplan::Floorplan::generate_with_size(
                seed,
                indoor_layout,
                map_size,
                overrides.cp_count,
                ownership_regime,
            );
            let fy = crate::world::floorplan::BASE_FLOOR_Y;
            cp_count = fp.cp_count;
            hero_focus_xz = fp.hero_focus_xz;
            for (i, slot) in command_posts.iter_mut().enumerate().take(cp_count) {
                *slot = CommandPostSpec {
                    id: i,
                    name: fp.cp_names[i],
                    x: fp.cp_world_xz[i].x,
                    z: fp.cp_world_xz[i].y,
                    target_height: fy,
                    flat_radius: 18.0,
                    initial_faction: fp.cp_factions[i],
                };
            }
            corridor_count = 0;
        } else {
            // Outdoor Layout-First: evaluate seeded MapSize-scaled terrain heightfield FIRST,
            // then select 3..=9 strategic Command Post locations via topological pocket scoring
            // & anti-center-clumping farthest-point sampling.
            let (lo_cp, hi_cp) = map_size.default_cp_range();
            cp_count = overrides
                .cp_count
                .unwrap_or_else(|| rng_obj.range_usize(lo_cp, hi_cp + 1))
                .clamp(MIN_CPS, MAX_CPS);

            let raw_h = |wx: f32, wz: f32| -> f32 {
                raw_outdoor_height(archetype, &noise, cos_axis, sin_axis, scale, wx, wz)
            };
            // Max walkable slope threshold: tan(22 deg) ~= 0.404
            const MAX_SLOPE_GRAD: f32 = 0.404;
            let slope_grad = |wx: f32, wz: f32| -> f32 {
                let eps = 8.0;
                let dx = (raw_h(wx + eps, wz) - raw_h(wx - eps, wz)) / (2.0 * eps);
                let dz = (raw_h(wx, wz + eps) - raw_h(wx, wz - eps)) / (2.0 * eps);
                (dx * dx + dz * dz).sqrt()
            };
            let flatness_penalty = |wx: f32, wz: f32| -> f32 {
                let hc = raw_h(wx, wz);
                let mut hmin = hc;
                let mut hmax = hc;
                for &(dx, dz) in &[(-14.0f32, 0.0f32), (14.0, 0.0), (0.0, -14.0), (0.0, 14.0)] {
                    let h = raw_h(wx + dx, wz + dz);
                    hmin = hmin.min(h);
                    hmax = hmax.max(h);
                }
                hmax - hmin
            };

            let mut uvs = [Vec2::ZERO; MAX_CPS];

            // 1. Score opposite perimeter terrain pockets for maximally separated Home Bases
            let home_min_r = 142.0 * scale;
            let home_max_r = (176.0 * scale).min(256.0);
            let pick_home_uv = |sign_v: f32, rng: &mut Rng| -> Vec2 {
                let mut best = Vec2::new(0.0, sign_v * home_dist.clamp(home_min_r, home_max_r));
                let mut best_score = f32::NEG_INFINITY;
                for iu in -2..=2i32 {
                    for &rm in &[0.96f32, 1.00, 1.03] {
                        let u = (iu as f32) * 14.0 * scale + rng.range_f32(-4.0, 4.0) * scale;
                        let v = sign_v * home_dist * rm;
                        let len = (u * u + v * v).sqrt();
                        if len < home_min_r || len > home_max_r {
                            continue;
                        }
                        let w = to_world(u, v);
                        let g = slope_grad(w.x, w.y);
                        let fp = flatness_penalty(w.x, w.y);
                        let cliff_pen = if g > MAX_SLOPE_GRAD { 240.0 } else { 0.0 };
                        let sc = -fp * 2.5 - g * 65.0 - cliff_pen + rng.range_f32(-4.0, 4.0);
                        if sc > best_score {
                            best_score = sc;
                            best = Vec2::new(u, v);
                        }
                    }
                }
                best
            };
            let van_uv = pick_home_uv(-1.0, &mut rng_obj);
            let dom_uv = match symmetry {
                SymmetryMode::Rotational180 => Vec2::new(-van_uv.x, -van_uv.y),
                SymmetryMode::MirrorAxis => Vec2::new(van_uv.x, -van_uv.y),
                SymmetryMode::Asymmetric => pick_home_uv(1.0, &mut rng_obj),
            };
            uvs[0] = van_uv;
            uvs[1] = dom_uv;
            let mut placed = 2usize;

            // 2. Anti-center-clumping layout roll: majority of outdoor maps avoid placing a CP
            //    at (0, 0), producing split-flank rings around central peaks/calderas or ridge chains!
            let avoid_center_prob = match archetype {
                MapArchetype::CalderaBasin
                | MapArchetype::TwinRidges
                | MapArchetype::Archipelago => 0.78,
                MapArchetype::CanyonCitadel | MapArchetype::MountainPass => 0.62,
            };
            let avoid_center = rng_obj.next_bool(avoid_center_prob);
            let center_excl_r = if avoid_center { 46.0 * scale } else { 0.0 };

            let base_sep = if cp_count >= 7 {
                86.0
            } else if cp_count >= 5 {
                96.0
            } else {
                112.0
            };
            let min_sep = (base_sep * scale).max(70.0);
            let max_r = (home_dist * 0.92).min(248.0);
            let mut rem = cp_count - 2;

            // Odd CP count under Rotational180: only anchor origin on non-avoid_center maps;
            // otherwise pick an equidistant off-center neutral midline overlook (`v == 0, |u| >= 50*scale`)
            // preserving fair Vanguard/Dominion travel distance with ZERO middle CP!
            if rem % 2 == 1 && symmetry == SymmetryMode::Rotational180 {
                if !avoid_center {
                    uvs[placed] = Vec2::ZERO;
                } else {
                    let side = if rng_obj.next_bool(0.5) { 1.0f32 } else { -1.0 };
                    let mut best_mid = Vec2::new(side * 72.0 * scale, 0.0);
                    let mut best_sc = f32::NEG_INFINITY;
                    for step in 0..7usize {
                        let u_mag = (50.0 + (step as f32) * 12.0) * scale;
                        if u_mag > max_r * 0.88 {
                            continue;
                        }
                        let cand = Vec2::new(side * u_mag, 0.0);
                        let min_d = (cand - uvs[0]).length().min((cand - uvs[1]).length());
                        if min_d < min_sep {
                            continue;
                        }
                        let w = to_world(cand.x, cand.y);
                        let g = slope_grad(w.x, w.y);
                        let fp = flatness_penalty(w.x, w.y);
                        let cliff_pen = if g > MAX_SLOPE_GRAD { 220.0 } else { 0.0 };
                        let sc = min_d.min(150.0 * scale) - fp * 2.2 - g * 55.0 - cliff_pen
                            + rng_obj.range_f32(-8.0, 8.0);
                        if sc > best_sc {
                            best_sc = sc;
                            best_mid = cand;
                        }
                    }
                    uvs[placed] = best_mid;
                }
                placed += 1;
                rem -= 1;
            }

            // 3. Farthest-point topological candidate sampling across the MapSize-scaled theater
            while rem > 0 && placed < cp_count {
                let pair_mode = rem >= 2 && symmetry != SymmetryMode::Asymmetric;
                let mut best_uv = Vec2::ZERO;
                let mut best_score = f32::NEG_INFINITY;

                for pass in 0..2u8 {
                    let strict_slope = pass == 0;
                    let pass_min_sep = if pass == 0 { min_sep } else { min_sep * 0.78 };
                    for iu in -4..=4i32 {
                        for iv in -4..=4i32 {
                            let u =
                                (iu as f32) * 38.0 * scale + rng_obj.range_f32(-6.0, 6.0) * scale;
                            let v =
                                (iv as f32) * 36.0 * scale + rng_obj.range_f32(-6.0, 6.0) * scale;
                            let cand = Vec2::new(u, v);
                            let r_c = cand.length();
                            if r_c > max_r || (strict_slope && r_c < center_excl_r) {
                                continue;
                            }
                            let mate = if symmetry == SymmetryMode::Rotational180 {
                                Vec2::new(-u, -v)
                            } else {
                                Vec2::new(-u, v)
                            };
                            if pair_mode {
                                if (cand - mate).length() < pass_min_sep {
                                    continue;
                                }
                                if symmetry == SymmetryMode::Rotational180
                                    && (u > 0.0 || (u == 0.0 && v > 0.0))
                                {
                                    continue;
                                }
                                if symmetry == SymmetryMode::MirrorAxis && u >= -pass_min_sep * 0.5
                                {
                                    continue;
                                }
                            }
                            let mut min_d = f32::INFINITY;
                            for &p in &uvs[..placed] {
                                min_d = min_d.min((cand - p).length());
                                if pair_mode {
                                    min_d = min_d.min((mate - p).length());
                                }
                            }
                            if min_d < pass_min_sep {
                                continue;
                            }
                            let w = to_world(u, v);
                            let g = slope_grad(w.x, w.y);
                            if strict_slope && g > MAX_SLOPE_GRAD {
                                continue;
                            }
                            let flat_pen = flatness_penalty(w.x, w.y);
                            let hc = raw_h(w.x, w.y);
                            let edge_margin = (max_r - r_c).clamp(0.0, 42.0 * scale);
                            let ridge_pref = match archetype {
                                MapArchetype::CalderaBasin => (58.0 - hc).abs() * -0.16,
                                MapArchetype::TwinRidges | MapArchetype::MountainPass => {
                                    (hc - 28.0).clamp(0.0, 36.0) * 0.35
                                }
                                MapArchetype::Archipelago => (hc - 22.0).clamp(0.0, 34.0) * 0.28,
                                MapArchetype::CanyonCitadel => (42.0 - hc).abs() * -0.10,
                            };
                            let score = min_d.min(160.0 * scale) - flat_pen * 2.2 - g * 42.0
                                + edge_margin * 0.22
                                + ridge_pref
                                + rng_obj.range_f32(-10.0, 10.0);
                            if score > best_score {
                                best_score = score;
                                best_uv = cand;
                            }
                        }
                    }
                    if best_score.is_finite() {
                        break;
                    }
                }
                if best_score.is_finite() {
                    uvs[placed] = best_uv;
                    placed += 1;
                    rem -= 1;
                    if pair_mode && placed < cp_count && rem > 0 {
                        uvs[placed] = if symmetry == SymmetryMode::Rotational180 {
                            Vec2::new(-best_uv.x, -best_uv.y)
                        } else {
                            Vec2::new(-best_uv.x, best_uv.y)
                        };
                        placed += 1;
                        rem -= 1;
                    }
                } else {
                    // Maximally separated ring fallback so CPs NEVER bunch together
                    let mut fb_uv = Vec2::new(96.0 * scale, 0.0);
                    let mut fb_d = f32::NEG_INFINITY;
                    for k in 0..24usize {
                        let ang = (k as f32) * (TAU / 24.0);
                        for &rm in &[0.58f32, 0.78] {
                            let cand = Vec2::new(ang.cos(), ang.sin()) * (max_r * rm);
                            let mut md = f32::INFINITY;
                            for &p in &uvs[..placed] {
                                md = md.min((cand - p).length());
                            }
                            if md > fb_d {
                                fb_d = md;
                                fb_uv = cand;
                            }
                        }
                    }
                    uvs[placed] = fb_uv;
                    placed += 1;
                    rem -= 1;
                }
            }

            // Reorder: index 0 = Vanguard Home, last = Dominion Home, interior sorted by frontline v
            let mut ordered_uv = [Vec2::ZERO; MAX_CPS];
            ordered_uv[0] = uvs[0];
            ordered_uv[cp_count - 1] = uvs[1];
            let mid_n = cp_count - 2;
            let mut mids = [Vec2::ZERO; MAX_CPS];
            mids[..mid_n].copy_from_slice(&uvs[2..cp_count]);
            for i in 1..mid_n {
                let key = mids[i];
                let mut j = i;
                while j > 0
                    && (mids[j - 1].y > key.y
                        || ((mids[j - 1].y - key.y).abs() < 1.0 && mids[j - 1].x > key.x))
                {
                    mids[j] = mids[j - 1];
                    j -= 1;
                }
                mids[j] = key;
            }
            ordered_uv[1..(1 + mid_n)].copy_from_slice(&mids[..mid_n]);

            let mut factions = [Faction::Neutral; MAX_CPS];
            ownership_regime.assign(cp_count, &mut rng_obj, &mut factions);

            let r_scale = scale.clamp(0.84, 1.08);
            let field_r = (if cp_count >= 7 {
                23.5
            } else if cp_count >= 5 {
                25.0
            } else {
                26.5
            }) * r_scale;
            let home_r = 27.5 * r_scale;
            let cp_min_h = liquid_level.map_or(18.0, |ly| ly + 3.8);
            for i in 0..cp_count {
                let uv = ordered_uv[i];
                let w = to_world(uv.x, uv.y);
                let mut h = clamp(raw_h(w.x, w.y), cp_min_h, 74.0);
                // Enforce exact height symmetry between paired opposing CPs under Rotational180
                if symmetry == SymmetryMode::Rotational180 {
                    let mirror_w = to_world(-uv.x, -uv.y);
                    let hm = clamp(raw_h(mirror_w.x, mirror_w.y), cp_min_h, 74.0);
                    h = (h + hm) * 0.5;
                }
                let is_home = i == 0 || i == cp_count - 1;
                let name_idx = if i == 0 {
                    0
                } else if i == cp_count - 1 {
                    MAX_CPS - 1
                } else {
                    1 + ((i - 1) * (MAX_CPS - 2)) / (mid_n.max(1))
                };
                command_posts[i] = CommandPostSpec {
                    id: i,
                    name: cp_names[name_idx.min(MAX_CPS - 1)],
                    x: w.x,
                    z: w.y,
                    target_height: h,
                    flat_radius: if is_home { home_r } else { field_r },
                    initial_faction: factions[i],
                };
            }

            // Pick outdoor hero focus: interior CP closest to battlefield origin
            let mut best_c = 0usize;
            let mut best_d2 = f32::INFINITY;
            for (i, cp) in command_posts.iter().enumerate().take(cp_count) {
                let d2 = cp.x * cp.x + cp.z * cp.z;
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_c = i;
                }
            }
            if best_c != 0 && best_c != cp_count - 1 {
                command_posts[best_c].flat_radius =
                    command_posts[best_c].flat_radius.max(27.5 * r_scale);
            }
            hero_focus_xz = Vec2::new(command_posts[best_c].x, command_posts[best_c].z);

            // 2. Place 6 dedicated Starfighter Landing Pads tucked safely beside Home & Flank CPs
            //    with guaranteed clearance from ALL cp_count CPs, compounds, and each other!
            let dom_id = cp_count - 1;
            let flank_a = if cp_count >= 4 { 1 } else { 0 };
            let flank_b = if cp_count >= 4 { cp_count - 2 } else { dom_id };
            let pad_specs: [(usize, f32, Vec2); 6] = [
                (0, 18.0, Vec2::new(-38.0, -34.0)),
                (0, 18.0, Vec2::new(38.0, -34.0)),
                (flank_a, 16.5, Vec2::new(-40.0, -28.0)),
                (flank_b, 16.5, Vec2::new(40.0, 28.0)),
                (dom_id, 18.0, Vec2::new(-38.0, 34.0)),
                (dom_id, 18.0, Vec2::new(38.0, 34.0)),
            ];
            let pad_r_scale = scale.clamp(0.86, 1.08);
            for (i, &(owner_cp, radius, base_off)) in pad_specs.iter().enumerate() {
                let owner_uv = ordered_uv[owner_cp];
                let out_dir = owner_uv.normalize_or_zero();
                let mut chosen_w = to_world(
                    owner_uv.x + base_off.x * pad_r_scale,
                    owner_uv.y + base_off.y * pad_r_scale,
                );
                let mut found = false;
                let base_ang = base_off.y.atan2(base_off.x);
                'pad_search: for &r_base in &[50.0f32, 56.0, 62.0, 46.0] {
                    let r = r_base * pad_r_scale;
                    for k in 0..16 {
                        let a = base_ang + (k as f32) * (TAU / 16.0);
                        let cand_uv = owner_uv + Vec2::new(a.cos() * r, a.sin() * r);
                        let cw = to_world(cand_uv.x, cand_uv.y);
                        let clear_cps = (0..cp_count).all(|ci| {
                            let d =
                                Vec2::new(cw.x - command_posts[ci].x, cw.y - command_posts[ci].z)
                                    .length();
                            d >= radius + command_posts[ci].flat_radius.max(20.0) + 4.0
                        });
                        let clear_pads = (0..i).all(|pi| {
                            let d = Vec2::new(cw.x - landing_pads[pi].x, cw.y - landing_pads[pi].z)
                                .length();
                            d >= radius + landing_pads[pi].radius + 11.0
                        });
                        if clear_cps && clear_pads {
                            chosen_w = cw;
                            found = true;
                            break 'pad_search;
                        }
                    }
                }
                if !found {
                    let fallback = owner_uv + base_off * pad_r_scale + out_dir * 20.0;
                    chosen_w = to_world(fallback.x, fallback.y);
                }
                let to_center = Vec2::new(-chosen_w.x, -chosen_w.y).normalize_or_zero();
                let yaw = (-to_center.x).atan2(-to_center.y);
                landing_pads[i] = LandingPadSpec {
                    id: i,
                    name: PAD_NAMES[i],
                    x: chosen_w.x,
                    z: chosen_w.y,
                    target_height: command_posts[owner_cp].target_height,
                    yaw,
                    radius,
                    owner_cp,
                };
            }

            // 3. Build connected walkable/drivable Corridor Network (`corridors[0..2]` = main lanes,
            //    followed by Prim MST + flanking cross-loops scaled cleanly with MapSize!)
            let mut cn = 0usize;
            let mut adj = [[false; MAX_CPS]; MAX_CPS];
            let cw_mul = scale.clamp(0.88, 1.12);
            let add_corr = |corridors: &mut [CorridorSpec; MAX_CORRIDORS],
                            cn: &mut usize,
                            adj: &mut [[bool; MAX_CPS]; MAX_CPS],
                            ia: usize,
                            ib: usize,
                            hw: f32,
                            skirt: f32| {
                if ia == ib || adj[ia][ib] || *cn >= MAX_CORRIDORS {
                    return;
                }
                adj[ia][ib] = true;
                adj[ib][ia] = true;
                let ca = command_posts[ia];
                let cb = command_posts[ib];
                corridors[*cn] = CorridorSpec {
                    a: Vec2::new(ca.x, ca.z),
                    b: Vec2::new(cb.x, cb.z),
                    ha: ca.target_height,
                    hb: cb.target_height,
                    half_width: hw * cw_mul,
                    skirt: skirt * cw_mul,
                    cp_a: ia as u8,
                    cp_b: ib as u8,
                };
                *cn += 1;
            };
            // Primary assault spine through focal interior CP (`corridors[0..2]`)
            let mid_cp = if best_c != 0 && best_c != dom_id {
                best_c
            } else {
                cp_count / 2
            };
            add_corr(&mut corridors, &mut cn, &mut adj, 0, mid_cp, 18.0, 26.0);
            add_corr(
                &mut corridors,
                &mut cn,
                &mut adj,
                mid_cp,
                dom_id,
                18.0,
                26.0,
            );

            // Prim-style spanning connectivity ensuring 100% of CPs are linked cleanly
            let mut in_tree = [false; MAX_CPS];
            in_tree[0] = true;
            in_tree[mid_cp] = true;
            in_tree[dom_id] = true;
            for _ in 0..cp_count {
                let mut best_pair: Option<(usize, usize, f32)> = None;
                for i in 0..cp_count {
                    if !in_tree[i] {
                        continue;
                    }
                    for j in 0..cp_count {
                        if in_tree[j] {
                            continue;
                        }
                        let d = Vec2::new(
                            command_posts[i].x - command_posts[j].x,
                            command_posts[i].z - command_posts[j].z,
                        )
                        .length();
                        if best_pair.is_none_or(|(_, _, bd)| d < bd) {
                            best_pair = Some((i, j, d));
                        }
                    }
                }
                if let Some((a, b, _)) = best_pair {
                    in_tree[b] = true;
                    add_corr(&mut corridors, &mut cn, &mut adj, a, b, 14.5, 22.0);
                } else {
                    break;
                }
            }
            // Add up to 4 shortest non-tree cross-edges for redundant flanking loops
            let target_corrs = (cp_count + 3).min(MAX_CORRIDORS);
            let max_cross_d = 250.0 * scale.max(0.75);
            while cn < target_corrs {
                let mut best_pair: Option<(usize, usize, f32)> = None;
                for i in 0..cp_count {
                    for j in (i + 1)..cp_count {
                        if adj[i][j] {
                            continue;
                        }
                        let d = Vec2::new(
                            command_posts[i].x - command_posts[j].x,
                            command_posts[i].z - command_posts[j].z,
                        )
                        .length();
                        if d < max_cross_d && best_pair.is_none_or(|(_, _, bd)| d < bd) {
                            best_pair = Some((i, j, d));
                        }
                    }
                }
                if let Some((a, b, _)) = best_pair {
                    add_corr(&mut corridors, &mut cn, &mut adj, a, b, 13.5, 20.0);
                } else {
                    break;
                }
            }
            corridor_count = cn;

            // Relax nearby & corridor-linked CP heights so every ramp, crossing corridor, and pad
            // skirt stays gently walkable & drivable (`slope <= 0.16`, `normal.y >= 0.85`).
            for _ in 0..10 {
                for corr in corridors.iter().take(corridor_count) {
                    let (ia, ib) = (corr.cp_a as usize, corr.cp_b as usize);
                    let (ca, cb) = (command_posts[ia], command_posts[ib]);
                    let d = Vec2::new(ca.x - cb.x, ca.z - cb.z).length();
                    let max_dh = (d - ca.flat_radius - cb.flat_radius).max(22.0) * 0.14;
                    relax_cp_pair(&mut command_posts, ia, ib, max_dh);
                }
                let pair_relax_r = 185.0 * scale.max(0.8);
                for i in 0..cp_count {
                    for j in (i + 1)..cp_count {
                        let d = Vec2::new(
                            command_posts[i].x - command_posts[j].x,
                            command_posts[i].z - command_posts[j].z,
                        )
                        .length();
                        if d < pair_relax_r {
                            relax_cp_pair(
                                &mut command_posts,
                                i,
                                j,
                                ((d - 42.0).max(22.0) * 0.11).min(14.0),
                            );
                        }
                    }
                }
                for pad in &landing_pads {
                    let pp = Vec2::new(pad.x, pad.z);
                    for corr in corridors.iter().take(corridor_count) {
                        let (t, d_seg) = seg_closest_t_dist(pp, corr.a, corr.b);
                        if d_seg < pad.radius + 20.0 {
                            let corr_h = lerp(
                                command_posts[corr.cp_a as usize].target_height,
                                command_posts[corr.cp_b as usize].target_height,
                                smoothstep(0.0, 1.0, t),
                            );
                            let owner = pad.owner_cp;
                            let dh = command_posts[owner].target_height - corr_h;
                            if dh.abs() > 6.5 {
                                let shift = (dh.abs() - 6.5) * 0.60 * dh.signum();
                                command_posts[owner].target_height -= shift;
                                command_posts[corr.cp_a as usize].target_height += shift * 0.25;
                                command_posts[corr.cp_b as usize].target_height += shift * 0.25;
                            }
                        }
                    }
                }
                if symmetry == SymmetryMode::Rotational180 {
                    let h_avg = (command_posts[0].target_height
                        + command_posts[cp_count - 1].target_height)
                        * 0.5;
                    command_posts[0].target_height = h_avg.max(cp_min_h);
                    command_posts[cp_count - 1].target_height = h_avg.max(cp_min_h);
                }
                for cp in command_posts.iter_mut().take(cp_count) {
                    cp.target_height = cp.target_height.max(cp_min_h);
                }
            }
            for ci in 0..corridor_count {
                corridors[ci].ha = command_posts[corridors[ci].cp_a as usize].target_height;
                corridors[ci].hb = command_posts[corridors[ci].cp_b as usize].target_height;
            }
            for pad in &mut landing_pads {
                pad.target_height = command_posts[pad.owner_cp].target_height;
            }
        }

        // 4. Derive smooth 4-point hover-tank patrol loops along primary assault corridors
        let make_tank_lane = |idx: usize, sign: f32| -> [Vec2; 4] {
            if corridor_count > idx {
                let c = corridors[idx];
                let (a, b) = if sign > 0.0 { (c.a, c.b) } else { (c.b, c.a) };
                let dir = (c.b - c.a).normalize_or_zero();
                let perp = Vec2::new(-dir.y, dir.x) * sign;
                [
                    a.lerp(b, 0.31) - perp * 4.2,
                    a.lerp(b, 0.50) + perp * 4.2,
                    a.lerp(b, 0.69) - perp * 3.8,
                    a.lerp(b, 0.52) - perp * 5.0,
                ]
            } else {
                let s = -sign;
                [
                    to_world(5.0 * s, home_dist * 0.69 * s),
                    to_world(-5.0 * s, home_dist * 0.50 * s),
                    to_world(4.5 * s, home_dist * 0.31 * s),
                    to_world(6.0 * s, home_dist * 0.48 * s),
                ]
            }
        };
        let tank_lanes = [make_tank_lane(0, 1.0), make_tank_lane(1, -1.0)];

        // 5. Seeded Orbital Arena: tighter symmetric Capital Cruiser standoff + asteroid pattern
        let orb_yaw = axis_yaw + rng_orb.range_f32(-0.48, 0.48);
        let (os, oc) = orb_yaw.sin_cos();
        let orb_half_sep = rng_orb.range_f32(460.0, 560.0);
        let orb_base_y = rng_orb.range_f32(3520.0, 3680.0);
        let orb_delta_y = rng_orb.range_f32(-70.0, 70.0);
        let vanguard_pos = Vec3::new(
            -os * orb_half_sep,
            orb_base_y - orb_delta_y,
            -oc * orb_half_sep,
        );
        let dominion_pos = Vec3::new(
            os * orb_half_sep,
            orb_base_y + orb_delta_y,
            oc * orb_half_sep,
        );
        let asteroid_pattern = match rng_orb.range_usize(0, 3) {
            0 => AsteroidPattern::DebrisBelt,
            1 => AsteroidPattern::TwinClusters,
            _ => AsteroidPattern::HighOrbitRing,
        };
        let orbital = OrbitalSpec {
            vanguard_pos,
            dominion_pos,
            asteroid_pattern,
            cloud_min_y: bdef.cloud_alt[0],
            cloud_max_y: bdef.cloud_alt[1],
        };

        Self {
            seed,
            sector_code,
            sector_num,
            archetype,
            indoor_layout,
            ownership_regime,
            biome,
            liquid_kind,
            liquid_level,
            weather,
            building_density,
            map_size,
            symmetry,
            axis_yaw,
            cos_axis,
            sin_axis,
            noise,
            command_posts,
            cp_count,
            landing_pads,
            corridors,
            corridor_count,
            tank_lanes,
            hero_focus_xz,
            orbital,
            sun_dir,
            sun_color,
            player_faction,
            city_skyline: overrides.city_skyline,
            lighting_mood: overrides.lighting_mood,
        }
    }

    /// Returns `true` when this map runs in procedural Indoor Base mode (`BuildingDensity::Indoor`).
    #[inline]
    pub const fn is_indoor(&self) -> bool {
        self.building_density.is_indoor()
    }

    /// Active slice of Command Posts (`3..=9`).
    #[inline]
    pub fn cps(&self) -> &[CommandPostSpec] {
        &self.command_posts[..self.cp_count]
    }

    /// Active slice of carved outdoor corridors (`<= MAX_CORRIDORS`).
    #[inline]
    pub fn corridors(&self) -> &[CorridorSpec] {
        &self.corridors[..self.corridor_count]
    }

    /// Index of the Vanguard Home Command Post (`0`).
    #[inline]
    pub const fn vanguard_home_cp(&self) -> usize {
        0
    }

    /// Index of the Dominion Home Command Post (`cp_count - 1`).
    #[inline]
    pub const fn dominion_home_cp(&self) -> usize {
        self.cp_count.saturating_sub(1)
    }

    /// Index of the Command Post closest to `hero_focus_xz`.
    #[inline]
    pub fn center_cp_idx(&self) -> usize {
        let mut best = 0usize;
        let mut best_d2 = f32::INFINITY;
        for (i, cp) in self.cps().iter().enumerate() {
            let dx = cp.x - self.hero_focus_xz.x;
            let dz = cp.z - self.hero_focus_xz.y;
            let d2 = dx * dx + dz * dz;
            if d2 < best_d2 {
                best_d2 = d2;
                best = i;
            }
        }
        best
    }

    /// Converts local frontline coordinates `(u = right, v = Vanguard->Dominion)` to world `(x, z)`.
    #[inline]
    pub fn local_to_world_xz(&self, u: f32, v: f32) -> Vec2 {
        Vec2::new(
            u * self.cos_axis + v * self.sin_axis,
            -u * self.sin_axis + v * self.cos_axis,
        )
    }

    /// Converts world `(x, z)` into frontline-aligned `(u, v)`.
    #[inline]
    pub fn world_to_local_xz(&self, x: f32, z: f32) -> Vec2 {
        Vec2::new(
            x * self.cos_axis - z * self.sin_axis,
            x * self.sin_axis + z * self.cos_axis,
        )
    }

    /// Returns the 4 compact `float4` shader uniforms synchronizing sky, fog, terrain, and planet.
    /// When `self.lighting_mood` is `Some(_)`, applies mood sky/ambient scaling while preserving
    /// all `.w` control channels and enforcing a crisp readable ambient floor on `Night` worlds.
    #[inline]
    pub fn biome_uniforms(&self) -> [[f32; 4]; 4] {
        let b = self.biome.def();
        let mut zen = b.sky_zenith;
        let mut hor = b.sky_horizon;
        let mut pol = b.ground_pole;
        let ocn = b.planet_ocean;
        if let Some(mood) = self.lighting_mood {
            match mood {
                LightingMood::Day => {
                    zen[0] = (zen[0] * 1.05).max(0.012);
                    zen[1] = (zen[1] * 1.12).max(0.048);
                    zen[2] = (zen[2] * 1.10).max(0.24);
                    hor[0] = (hor[0] * 1.05).max(0.18);
                    hor[1] = (hor[1] * 1.12).max(0.26);
                    hor[2] = (hor[2] * 1.12).max(0.38);
                }
                LightingMood::Dusk => {
                    zen[0] = clamp(zen[0] * 0.95 + 0.014, 0.014, 0.12);
                    zen[1] = clamp(zen[1] * 0.48, 0.012, 0.10);
                    zen[2] = clamp(zen[2] * 0.56, 0.060, 0.28);
                    hor[0] = clamp(hor[0] * 1.24 + 0.14, 0.28, 0.68);
                    hor[1] = clamp(hor[1] * 0.68 + 0.04, 0.14, 0.34);
                    hor[2] = clamp(hor[2] * 0.44 + 0.02, 0.07, 0.26);
                }
                LightingMood::Night => {
                    zen[0] = clamp(zen[0] * 0.28, 0.012, 0.032);
                    zen[1] = clamp(zen[1] * 0.30, 0.026, 0.056);
                    zen[2] = clamp(zen[2] * 0.26, 0.076, 0.135);
                    hor[0] = clamp(hor[0] * 0.24, 0.058, 0.110);
                    hor[1] = clamp(hor[1] * 0.30, 0.095, 0.155);
                    hor[2] = clamp(hor[2] * 0.34, 0.190, 0.260);
                    pol[0] = clamp(pol[0] * 0.70, 0.22, 0.70);
                    pol[1] = clamp(pol[1] * 0.74, 0.24, 0.74);
                    pol[2] = clamp(pol[2] * 0.84, 0.28, 0.84);
                }
            }
        }
        [zen, hor, pol, ocn]
    }

    /// Distance from world `(x, z)` to the nearest carved corridor centerline.
    #[inline(never)]
    pub fn min_corridor_dist(&self, x: f32, z: f32) -> f32 {
        let p = Vec2::new(x, z);
        self.corridors().iter().fold(f32::INFINITY, |best, c| {
            best.min(seg_closest_t_dist(p, c.a, c.b).1)
        })
    }

    /// Unified deterministic analytical heightfield shared identically by `procgen`, `world`,
    /// `sim`, and `ai`. Zero heap allocations; `< 65 ns` per query.
    #[inline(never)]
    pub fn terrain_height(&self, x: f32, z: f32) -> f32 {
        let dist_center = (x * x + z * z).sqrt();
        let fbm = analytical_fbm_raw(&self.noise, x, z);
        let ridge = canyon_ridge_raw(&self.noise, x, z);

        if self.is_indoor() {
            // Strictly flattened sub-base foundation pad (`BASE_FLOOR_Y - 0.6m`) sized to cover
            // the active MapSize floorplan + clear Starfighter launch aprons outside Hangar Bays.
            let base_sub = crate::world::floorplan::BASE_FLOOR_Y - 0.6;
            let (gw, gh) = self.map_size.indoor_dims();
            let half_x = (gw as f32) * crate::world::floorplan::CELL_SIZE * 0.5 + 72.0;
            let half_z = (gh as f32) * crate::world::floorplan::CELL_SIZE * 0.5 + 140.0;
            let outside_x = (x.abs() - half_x).max(0.0);
            let outside_z = (z.abs() - half_z).max(0.0);
            let pad_out = (outside_x * outside_x + outside_z * outside_z).sqrt();
            let outer_blend = smoothstep(0.0, 220.0, pad_out);
            let mut bh = base_sub + outer_blend * (fbm * 10.0 + ridge * 16.0);
            let outer_ring = smoothstep(680.0, 980.0, dist_center)
                * (1.0 - smoothstep(1550.0, 2350.0, dist_center));
            let mountain_peaks = self.noise.outer_ring_amp
                + 125.0 * canyon_ridge_raw(&self.noise, x * 0.85, z * 0.85)
                + 40.0 * fbm;
            bh += outer_ring * mountain_peaks;
            if dist_center > 1350.0 {
                let over = dist_center - 1350.0;
                bh -= (over * over) * 0.000038;
            }
            return bh;
        }

        let scale = map_size_feat_scale(self.map_size.outdoor_scale());
        // 1. Macro Archetype Silhouette (pre-CP raw terrain heightfield scaled to MapSize)
        let mut h = raw_outdoor_height(
            self.archetype,
            &self.noise,
            self.cos_axis,
            self.sin_axis,
            self.map_size.outdoor_scale(),
            x,
            z,
        );
        if self.archetype == MapArchetype::Archipelago {
            let base_sea = self.liquid_level.map_or(17.0, |ly| ly - 5.2) + fbm * 4.5;
            for cp in self.cps() {
                let d = ((x - cp.x).powi(2) + (z - cp.z).powi(2)).sqrt();
                let island = 1.0 - smoothstep(cp.flat_radius + 6.0, cp.flat_radius + 54.0, d);
                h = h.max(lerp(base_sea, cp.target_height, island));
            }
        }

        // 2. Carve guaranteed walkable & drivable corridors connecting all adjacent Command Posts
        let p = Vec2::new(x, z);
        let inv_s = 1.0 / scale.max(0.25);
        let u_loc = (x * self.cos_axis - z * self.sin_axis) * inv_s;
        let v_loc = (x * self.sin_axis + z * self.cos_axis) * inv_s;
        let river_m = river_carve_mask(
            self.archetype,
            &self.noise,
            u_loc,
            v_loc,
            x,
            z,
            dist_center * inv_s,
        );
        for c in self.corridors() {
            let (t, d) = seg_closest_t_dist(p, c.a, c.b);
            let mask = 1.0 - smoothstep(c.half_width, c.half_width + c.skirt, d);
            if mask > 0.0 {
                let mut target_h = lerp(c.ha, c.hb, smoothstep(0.0, 1.0, t)) + fbm * 1.4;
                if let Some(liq_y) = self.liquid_level {
                    if self.liquid_kind == LiquidKind::Lava {
                        // Dry basalt landbridges span molten lava channels cleanly
                        target_h = target_h.max(liq_y + 2.0);
                    } else if self.archetype == MapArchetype::Archipelago {
                        // Shallow fordable sandbar causeways connect low-lying Archipelago islands!
                        let valley_w = 1.0 - smoothstep(liq_y + 5.0, liq_y + 12.0, target_h);
                        let mid_dip = (t * PI).sin();
                        let ford_h = (liq_y - 0.50).max(target_h - 4.2);
                        target_h = lerp(target_h, ford_h, mid_dip * valley_w * 0.62);
                    } else if river_m > 0.0 {
                        // Smooth C2-continuous shallow ford crossing where meandering river crosses a low corridor
                        let ford_w = smoothstep(0.12, 0.88, river_m);
                        let valley_w = 1.0 - smoothstep(liq_y + 4.5, liq_y + 11.0, target_h);
                        let ford_h = (liq_y - 0.50).max(target_h - 3.6);
                        target_h = lerp(target_h, ford_h, ford_w * valley_w * 0.65);
                    }
                }
                h = lerp(h, target_h, mask * 0.985);
            }
        }

        // 3. Dramatic outer mountain ring framing the compact MapSize-scaled battlefield
        let map_s = self.map_size.outdoor_scale();
        let ring_in0 = 420.0 * map_s.clamp(0.75, 1.38);
        let ring_in1 = 660.0 * map_s.clamp(0.78, 1.35);
        let ring_out0 = 1040.0 * map_s.clamp(0.88, 1.25);
        let ring_out1 = 1660.0 * map_s.clamp(0.92, 1.15);
        let outer_ring = smoothstep(ring_in0, ring_in1, dist_center)
            * (1.0 - smoothstep(ring_out0, ring_out1, dist_center));
        let mountain_peaks = self.noise.outer_ring_amp
            + 125.0 * canyon_ridge_raw(&self.noise, x * 0.85, z * 0.85)
            + 40.0 * fbm;
        h += outer_ring * mountain_peaks;

        // 4. Smooth planetary curvature dropoff across the far outer apron
        let curve_r = 1350.0 * map_s.clamp(1.0, 1.08);
        if dist_center > curve_r {
            let over = dist_center - curve_r;
            h -= (over * over) * 0.000038;
        }

        // 5. Flatten Command Post plateaus cleanly (zero floating/clipping structures)
        for cp in self.cps() {
            let dx = x - cp.x;
            let dz = z - cp.z;
            let d = (dx * dx + dz * dz).sqrt();
            let blend = 1.0 - smoothstep(cp.flat_radius, cp.flat_radius + 22.0, d);
            if blend > 0.0 {
                h = lerp(h, cp.target_height, blend);
            }
        }

        // 6. Flatten Starfighter Landing Pads strictly level
        for pad in &self.landing_pads {
            let dx = x - pad.x;
            let dz = z - pad.z;
            let d = (dx * dx + dz * dz).sqrt();
            let blend = 1.0 - smoothstep(pad.radius, pad.radius + 14.0, d);
            if blend > 0.0 {
                h = lerp(h, pad.target_height, blend);
            }
        }

        h
    }

    /// Surface unit normal of the analytical terrain heightfield at `(x, z)`.
    #[inline(never)]
    pub fn terrain_normal(&self, x: f32, z: f32) -> Vec3 {
        let eps = 0.75;
        let h_l = self.terrain_height(x - eps, z);
        let h_r = self.terrain_height(x + eps, z);
        let h_d = self.terrain_height(x, z - eps);
        let h_u = self.terrain_height(x, z + eps);
        Vec3::new(h_l - h_r, 2.0 * eps, h_d - h_u).normalize_or_zero()
    }

    /// Normalized terrain biome weights `[valley_dust, canyon_rock, highland_ridge, pad_concrete]`.
    #[inline(never)]
    pub fn terrain_biome_weights(&self, x: f32, z: f32) -> [f32; 4] {
        let h = self.terrain_height(x, z);
        let n = self.terrain_normal(x, z);
        let slope = 1.0 - clamp(n.y, 0.0, 1.0);

        let is_city_mixed = self.city_skyline && self.building_density == BuildingDensity::Mixed;
        let mut concrete = 0.0f32;
        if is_city_mixed {
            for cp in self.cps() {
                let d = ((x - cp.x).powi(2) + (z - cp.z).powi(2)).sqrt();
                concrete =
                    concrete.max(1.0 - smoothstep(cp.flat_radius * 0.95, cp.flat_radius + 6.0, d));
            }
            let p = Vec2::new(x, z);
            for c in self.corridors() {
                let (_, d) = seg_closest_t_dist(p, c.a, c.b);
                concrete =
                    concrete.max(1.0 - smoothstep(c.half_width * 0.75, c.half_width + 3.0, d));
            }
        } else {
            for cp in self.cps() {
                let d = ((x - cp.x).powi(2) + (z - cp.z).powi(2)).sqrt();
                concrete = concrete.max(1.0 - smoothstep(cp.flat_radius * 0.65, cp.flat_radius, d));
            }
        }
        for pad in &self.landing_pads {
            let d = ((x - pad.x).powi(2) + (z - pad.z).powi(2)).sqrt();
            concrete = concrete.max(1.0 - smoothstep(pad.radius * 0.85, pad.radius + 4.0, d));
        }

        let city_damp = if is_city_mixed { 1.0 - concrete } else { 1.0 };
        let rock = smoothstep(0.12, 0.36, slope) * city_damp;
        let highland = smoothstep(62.0, 132.0, h) * (1.0 - rock * 0.5) * city_damp;
        let dust = (1.0 - rock) * (1.0 - highland) * (1.0 - concrete);

        let sum = (dust + rock + highland + concrete).max(1e-5);
        [dust / sum, rock / sum, highland / sum, concrete / sum]
    }
}

#[inline(never)]
fn analytical_fbm_raw(noise: &NoiseParams, x: f32, z: f32) -> f32 {
    let f = 0.00185 * noise.freq_scale;
    0.78 * fbm2d(
        (x + noise.offset_x) * f,
        (z + noise.offset_z) * f,
        noise.perlin_seed,
        3,
    )
}

#[inline(never)]
fn canyon_ridge_raw(noise: &NoiseParams, x: f32, z: f32) -> f32 {
    let f = 0.00145 * noise.freq_scale;
    let sx = (x + noise.offset_x * 0.65) * f;
    let sz = (z + noise.offset_z * 0.65) * f;
    let wx = perlin2d(
        sx * 0.72 + 4.1,
        sz * 0.72 - 2.7,
        noise.perlin_seed ^ 0xA5A5_5A5A,
    ) * 0.24;
    let wz = perlin2d(
        sx * 0.72 - 6.3,
        sz * 0.72 + 5.4,
        noise.perlin_seed ^ 0x3C3C_C3C3,
    ) * 0.24;
    let r = ridged_fbm2d(sx + wx, sz + wz, noise.perlin_seed ^ 0x7171_1717, 2);
    0.55 * r * r + 0.15 * r
}

/// Evaluates domain-warped meandering river / caldera lake carving mask in `[0.0, 1.0]`.
#[inline(never)]
fn river_carve_mask(
    archetype: MapArchetype,
    noise: &NoiseParams,
    u: f32,
    v: f32,
    x: f32,
    z: f32,
    dist_center: f32,
) -> f32 {
    if noise.liquid_kind == LiquidKind::None || archetype == MapArchetype::Archipelago {
        return 0.0;
    }
    let outer_fade = 1.0 - smoothstep(680.0, 880.0, dist_center);
    if outer_fade <= 0.001 {
        return 0.0;
    }
    let rs = noise.perlin_seed ^ SALT_RIVER;
    match archetype {
        MapArchetype::CalderaBasin => {
            // Flooded organic caldera basin moat + winding magma/water fissure channels
            let warp = perlin2d(x * 0.0028, z * 0.0028, rs) * 62.0;
            let rw = dist_center + warp;
            let ring_in = smoothstep(50.0, 95.0, rw);
            let ring_out = 1.0 - smoothstep(250.0, 345.0, rw);
            let channel = 1.0
                - smoothstep(
                    22.0,
                    64.0,
                    (u - noise.river_offset * 0.6
                        + perlin2d(v * 0.0022, u * 0.0014, rs ^ 17) * 120.0)
                        .abs(),
                );
            ((ring_in * ring_out).max(channel * 0.85)) * outer_fade
        }
        _ => {
            // Sinuous domain-warped meandering river valley crossing or flanking the battlefield
            let w1 = perlin2d(v * 0.0019 + 1.3, u * 0.0015 - 2.1, rs) * 155.0;
            let d1 = (u - noise.river_offset - w1).abs();
            let main_river = 1.0 - smoothstep(26.0, 112.0, d1);

            let w2 = perlin2d(u * 0.0020 - 3.7, v * 0.0016 + 4.2, rs ^ 0x55AA) * 145.0;
            let d2 = (v + noise.river_offset * 0.75 - w2).abs();
            let cross_trib = (1.0 - smoothstep(22.0, 102.0, d2)) * 0.88;

            main_river.max(cross_trib) * outer_fade
        }
    }
}

#[inline]
fn map_size_feat_scale(outdoor_scale: f32) -> f32 {
    outdoor_scale * 0.72
}

#[inline(never)]
fn raw_outdoor_height(
    archetype: MapArchetype,
    noise: &NoiseParams,
    cos_axis: f32,
    sin_axis: f32,
    scale: f32,
    x: f32,
    z: f32,
) -> f32 {
    let feat_s = map_size_feat_scale(scale);
    let inv_s = 1.0 / feat_s.max(0.25);
    let dist_center = (x * x + z * z).sqrt() * inv_s;
    let u = (x * cos_axis - z * sin_axis) * inv_s;
    let v = (x * sin_axis + z * cos_axis) * inv_s;
    let fbm = analytical_fbm_raw(noise, x, z);
    let ridge = canyon_ridge_raw(noise, x, z);

    let mut h = match archetype {
        MapArchetype::CanyonCitadel => {
            let vc = u - (v * noise.meander_freq).sin() * noise.meander_amp;
            let wall = smoothstep(125.0, 330.0, vc.abs());
            let mesa =
                48.0 + noise.wall_boost + 38.0 * ridge + 14.0 * ((v * 0.0052).cos() * 0.5 + 0.5);
            let mut bh = 22.0 + fbm * noise.fbm_amp + ridge * noise.ridge_amp;
            bh += wall * mesa;
            lerp(bh, 56.0, 1.0 - smoothstep(54.0, 145.0, dist_center))
        }
        MapArchetype::CalderaBasin => {
            let rim = smoothstep(235.0, 395.0, dist_center)
                * (1.0 - smoothstep(560.0, 790.0, dist_center));
            let rim_h = 54.0 + noise.wall_boost + 42.0 * ridge;
            let basin_damp = lerp(0.36, 1.0, smoothstep(110.0, 300.0, dist_center));
            22.0 + fbm * noise.fbm_amp * basin_damp
                + ridge * noise.ridge_amp * 0.55 * basin_damp
                + rim * rim_h
        }
        MapArchetype::TwinRidges => {
            let ridge_band =
                smoothstep(95.0, 225.0, u.abs()) * (1.0 - smoothstep(350.0, 540.0, u.abs()));
            let chasm = 1.0 - smoothstep(42.0, 150.0, u.abs());
            let mut bh = 24.0 + fbm * noise.fbm_amp * 0.78 + ridge * noise.ridge_amp * 0.72;
            bh += ridge_band * (50.0 + noise.wall_boost + 28.0 * ridge);
            lerp(bh, 15.0 + fbm * 5.0, chasm * 0.76)
        }
        MapArchetype::Archipelago => {
            // Multi-island Perlin continental uplift rising out of ocean / lava sea!
            let sea_y = if noise.liquid_kind != LiquidKind::None {
                noise.liquid_level
            } else {
                19.5
            };
            let cont = fbm2d(
                (x + noise.offset_x * 0.8) * 0.0021,
                (z + noise.offset_z * 0.8) * 0.0021,
                noise.perlin_seed ^ SALT_ISLAND,
                3,
            );
            let island_mask = smoothstep(0.06, 0.44, cont);
            let sea_bed = sea_y - 5.2 + fbm * 3.8;
            let island_peak = sea_y + 14.0 + ridge * 34.0 + (cont.max(0.0)) * 28.0;
            lerp(sea_bed, island_peak, island_mask)
        }
        MapArchetype::MountainPass => {
            let spine_d = (u * 0.78 - v * 0.62).abs();
            let spine = 1.0 - smoothstep(95.0, 360.0, spine_d);
            let crest_falloff = 1.0 - smoothstep(230.0, 680.0, dist_center);
            let mut bh = 23.0 + fbm * noise.fbm_amp * 0.85 + ridge * noise.ridge_amp * 0.85;
            bh += spine * (38.0 + 30.0 * crest_falloff + 24.0 * ridge);
            bh
        }
    };

    // Carve domain-warped meandering river / lava channels cleanly below `liquid_level`
    let rm = river_carve_mask(archetype, noise, u, v, x, z, dist_center);
    if rm > 0.001 {
        let bed_y = (noise.liquid_level - 4.0 - ridge * 1.2).max(h - 32.0);
        h = lerp(h, bed_y, rm * 0.99);
    }

    if noise.terrace_amp > 0.1 {
        h += (h * 0.22).sin() * noise.terrace_amp * smoothstep(28.0, 62.0, h);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_string_parser_supports_decimal_and_case_insensitive_text() {
        assert_eq!(parse_seed_str("42"), Some(42));
        assert_eq!(parse_seed_str("0"), Some(0));
        assert_eq!(parse_seed_str(""), None);
        let a = parse_seed_str("HOTH-7").expect("text seed");
        let b = parse_seed_str("hoth-7").expect("case insensitive");
        let c = parse_seed_str("MUSTAFAR-9").expect("distinct text seed");
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn map_generation_is_deterministic_and_diverse() {
        let a = MapSpec::generate(42, MapOverrides::default());
        let b = MapSpec::generate(42, MapOverrides::default());
        assert_eq!(a.biome, b.biome);
        assert_eq!(a.archetype, b.archetype);
        assert_eq!(a.axis_yaw, b.axis_yaw);
        assert_eq!(
            a.terrain_height(120.0, -85.0),
            b.terrain_height(120.0, -85.0)
        );

        // Across 24 consecutive seeds, multiple archetypes and biomes must appear
        let mut seen_biomes = [false; 5];
        let mut seen_archs = [false; 5];
        for s in 1..=24u64 {
            let m = MapSpec::generate(s, MapOverrides::default());
            assert_eq!(m.symmetry, SymmetryMode::Rotational180);
            seen_biomes[m.biome as usize] = true;
            seen_archs[m.archetype as usize] = true;
        }
        assert!(seen_biomes.iter().filter(|&&v| v).count() >= 4);
        assert!(seen_archs.iter().filter(|&&v| v).count() >= 4);
    }

    #[test]
    fn fuzz_100_seeds_satisfy_plateaus_symmetry_walkability_and_horizon() {
        let mut min_cps = usize::MAX;
        let mut max_cps = 0usize;
        let mut min_blank = usize::MAX;
        let mut max_blank = 0usize;
        for seed in 0..100u64 {
            let map = MapSpec::generate(seed * 7919 + 42, MapOverrides::default());
            let n = map.cp_count;
            assert!((MIN_CPS..=MAX_CPS).contains(&n));
            min_cps = min_cps.min(n);
            max_cps = max_cps.max(n);
            let blank = map
                .cps()
                .iter()
                .filter(|c| c.initial_faction == Faction::Neutral)
                .count();
            min_blank = min_blank.min(blank);
            max_blank = max_blank.max(blank);

            // 1. Default 180-degree rotational symmetry fairness on opposite home bases
            let c_van = Vec2::new(map.command_posts[0].x, map.command_posts[0].z);
            let c_dom = Vec2::new(map.command_posts[n - 1].x, map.command_posts[n - 1].z);
            assert!(
                (c_van + c_dom).length() < 0.5,
                "seed {seed}: asymmetric home bases"
            );
            assert!(
                (map.command_posts[0].target_height - map.command_posts[n - 1].target_height).abs()
                    < 0.1
            );
            let home_dist = c_van.length();
            assert!(
                (140.0..=180.0).contains(&home_dist),
                "seed {seed}: home distance {home_dist}m outside 140..180m"
            );

            // 2. Minimum inter-CP separation scaled cleanly across compact 3..=8 CPs
            for i in 0..n {
                for j in (i + 1)..n {
                    let pi = Vec2::new(map.command_posts[i].x, map.command_posts[i].z);
                    let pj = Vec2::new(map.command_posts[j].x, map.command_posts[j].z);
                    assert!(
                        (pi - pj).length() >= 68.0,
                        "seed {seed} ({n} CPs): CPs {i} & {j} too close ({:.1}m)",
                        (pi - pj).length()
                    );
                }
            }

            // 3. Strictly level Command Post plateaus
            for cp in map.cps() {
                let h0 = map.terrain_height(cp.x, cp.z);
                assert!(
                    (h0 - cp.target_height).abs() < 0.05,
                    "seed {seed} CP {} height {h0} != {}",
                    cp.name,
                    cp.target_height
                );
                let r = cp.flat_radius * 0.55;
                for k in 0..8 {
                    let a = (k as f32) * (TAU / 8.0);
                    let hs = map.terrain_height(cp.x + a.cos() * r, cp.z + a.sin() * r);
                    assert!(
                        (hs - cp.target_height).abs() < 0.35,
                        "seed {seed} CP {} uneven ring: {hs} vs {}",
                        cp.name,
                        cp.target_height
                    );
                }
                assert!(map.terrain_normal(cp.x, cp.z).y > 0.99);
            }

            // 4. Strictly level Landing Pads & non-overlapping pads
            for (i, pad) in map.landing_pads.iter().enumerate() {
                let h0 = map.terrain_height(pad.x, pad.z);
                assert!((h0 - pad.target_height).abs() < 0.05);
                let he = map.terrain_height(pad.x + pad.radius * 0.75, pad.z);
                assert!((he - pad.target_height).abs() < 0.15);
                for (j, other) in map.landing_pads.iter().enumerate() {
                    if i < j {
                        let d = Vec2::new(pad.x - other.x, pad.z - other.z).length();
                        assert!(d >= pad.radius + other.radius + 10.0);
                    }
                }
            }

            // 5. Walkable corridor connectivity between adjacent CPs (normal.y >= 0.78)
            for c in map.corridors() {
                for step in 1..12 {
                    let t = (step as f32) / 12.0;
                    let p = c.a.lerp(c.b, t);
                    let n = map.terrain_normal(p.x, p.y);
                    assert!(
                        n.y >= 0.78,
                        "seed {seed} ({:?}) steep corridor slope n.y={} at t={t}",
                        map.archetype,
                        n.y
                    );
                }
            }

            // 6. Planetary horizon curvature dropoff
            assert!(map.terrain_height(4800.0, 0.0) < -100.0);
        }
        assert!(
            min_cps == 4 && max_cps == 6,
            "100 Medium outdoor seeds must span Medium 4..=6 CP range, got {min_cps}..={max_cps}"
        );
        assert!(
            min_blank <= 1 && max_blank >= 4,
            "100 outdoor seeds must vary initial blank starts, got {min_blank}..={max_blank}"
        );
    }

    #[test]
    fn outdoor_layout_first_diversity_axes_non_center_and_map_size_scaling() {
        // 1. Verify Small / Medium / Large meaningfully scale outdoor span & default CP roll
        let mut avg_home = [0.0f32; 3];
        let mut min_cps = [usize::MAX; 3];
        let mut max_cps = [0usize; 3];
        const SEEDS: usize = 24;
        for (si, sz) in MapSize::ALL.into_iter().enumerate() {
            let (exp_lo, exp_hi) = sz.default_cp_range();
            for k in 0..SEEDS {
                let seed = 100 + (k as u64) * 3571 + (si as u64) * 19;
                let map = MapSpec::generate(
                    seed,
                    MapOverrides {
                        map_size: Some(sz),
                        ..MapOverrides::default()
                    },
                );
                assert_eq!(map.map_size, sz);
                assert!(
                    (exp_lo..=exp_hi).contains(&map.cp_count),
                    "{sz:?} seed {seed}: cp_count {} outside {exp_lo}..={exp_hi}",
                    map.cp_count
                );
                min_cps[si] = min_cps[si].min(map.cp_count);
                max_cps[si] = max_cps[si].max(map.cp_count);
                let home_r = Vec2::new(map.command_posts[0].x, map.command_posts[0].z).length();
                avg_home[si] += home_r;

                // All CPs must sit on flat walkable terrain & all corridors gently walkable
                for cp in map.cps() {
                    assert!(
                        map.terrain_normal(cp.x, cp.z).y > 0.99,
                        "{sz:?} seed {seed} CP {} slope unsafe",
                        cp.id
                    );
                }
                for c in map.corridors() {
                    for step in 1..10 {
                        let p = c.a.lerp(c.b, (step as f32) / 10.0);
                        assert!(
                            map.terrain_normal(p.x, p.y).y >= 0.78,
                            "{sz:?} seed {seed} steep corridor slope"
                        );
                    }
                }
            }
            avg_home[si] /= SEEDS as f32;
        }
        assert!(
            avg_home[0] < avg_home[1] * 0.78 && avg_home[2] > avg_home[1] * 1.32,
            "Outdoor playable radius must scale Small < Medium < Large, got {avg_home:?}"
        );
        assert_eq!(min_cps[0], 3);
        assert_eq!(max_cps[0], 4);
        assert_eq!(max_cps[2], 8);

        // 2. Verify across 24 seeds: varied battle axes (N/S, E/W, NW/SE, NE/SW),
        //    non-center-dominated layouts (zero CP near (0,0) on many seeds!), and varied blank starts!
        let mut seen_axes = [false; 4]; // 0=N/S, 1=NE/SW, 2=E/W, 3=NW/SE
        let mut no_center_cp_count = 0usize;
        let mut min_blank = usize::MAX;
        let mut max_blank = 0usize;
        for seed in 1u64..=24 {
            let map = MapSpec::generate(
                seed * 997 + 13,
                MapOverrides {
                    building_density: Some(BuildingDensity::Outdoor),
                    ..MapOverrides::default()
                },
            );
            let norm_a = (map.axis_yaw.rem_euclid(PI)) / PI; // [0..1)
            let bucket = ((norm_a * 4.0 + 0.5).floor() as usize) % 4;
            seen_axes[bucket] = true;

            let has_center_cp = map
                .cps()
                .iter()
                .any(|cp| (cp.x * cp.x + cp.z * cp.z).sqrt() < 42.0);
            if !has_center_cp {
                no_center_cp_count += 1;
            }
            let blank = map
                .cps()
                .iter()
                .filter(|c| c.initial_faction == Faction::Neutral)
                .count();
            min_blank = min_blank.min(blank);
            max_blank = max_blank.max(blank);
        }
        assert!(
            seen_axes.iter().filter(|&&v| v).count() >= 3,
            "Outdoor battle axes must span multiple compass orientations, got {seen_axes:?}"
        );
        assert!(
            no_center_cp_count >= 10,
            "Outdoor maps must NOT force a CP at (0,0) on every seed; only {no_center_cp_count}/24 lacked a center CP"
        );
        assert!(
            min_blank <= 1 && max_blank >= 4,
            "Outdoor maps must apply variable starting ownership regimes, got blank range {min_blank}..={max_blank}"
        );
    }

    #[test]
    fn all_five_archetypes_produce_dramatic_finite_relief() {
        for arch in MapArchetype::ALL {
            let map = MapSpec::generate(
                1337,
                MapOverrides {
                    archetype: Some(arch),
                    ..MapOverrides::default()
                },
            );
            let mut min_h = f32::INFINITY;
            let mut max_h = f32::NEG_INFINITY;
            for xi in -12..=12 {
                for zi in -12..=12 {
                    let x = (xi as f32) * 100.0;
                    let z = (zi as f32) * 100.0;
                    let h = map.terrain_height(x, z);
                    assert!(h.is_finite());
                    min_h = min_h.min(h);
                    max_h = max_h.max(h);
                    let n = map.terrain_normal(x, z);
                    assert!(n.y > 0.0 && (n.length() - 1.0).abs() < 1e-3);
                }
            }
            assert!(
                max_h - min_h > 55.0,
                "{arch:?} relief too flat: {min_h}..{max_h}"
            );
        }
    }

    #[test]
    fn tightened_pacing_and_zero_pad_overlaps_across_all_archetypes_and_symmetries() {
        const SYMS: [SymmetryMode; 3] = [
            SymmetryMode::Rotational180,
            SymmetryMode::MirrorAxis,
            SymmetryMode::Asymmetric,
        ];
        for arch in MapArchetype::OUTDOOR {
            for sym in SYMS {
                for s in 0..4u64 {
                    let map = MapSpec::generate(
                        500 + s * 97 + (arch as u64) * 13 + (sym as u64) * 3,
                        MapOverrides {
                            archetype: Some(arch),
                            symmetry: Some(sym),
                            ..MapOverrides::default()
                        },
                    );
                    let c0 = Vec2::new(map.command_posts[0].x, map.command_posts[0].z);
                    let c_dom = Vec2::new(
                        map.command_posts[map.cp_count - 1].x,
                        map.command_posts[map.cp_count - 1].z,
                    );

                    if sym == SymmetryMode::Rotational180 {
                        let d_home = c0.length();
                        assert!(
                            (140.0..=180.0).contains(&d_home),
                            "{arch:?} home dist {d_home}m"
                        );
                        assert!((c0 + c_dom).length() < 0.5);
                    }

                    // Orbital cruiser separation tightened to 920..1120m (half_sep 460..560m)
                    let orb_sep = map.orbital.vanguard_pos.distance(map.orbital.dominion_pos);
                    assert!(
                        (910.0..=1140.0).contains(&orb_sep),
                        "{arch:?}/{sym:?} cruiser sep {orb_sep}m"
                    );

                    // Home->Pad < 75m, zero pad overlap with any CP plinth (r=15m) or other pad
                    for (i, pad) in map.landing_pads.iter().enumerate() {
                        let pp = Vec2::new(pad.x, pad.z);
                        let owner = map.command_posts[pad.owner_cp];
                        let d_owner = (pp - Vec2::new(owner.x, owner.z)).length();
                        assert!(
                            d_owner < 75.0,
                            "{arch:?}/{sym:?} pad {i} too far from owner CP: {d_owner}m"
                        );
                        for cp in map.cps() {
                            let d_cp = (pp - Vec2::new(cp.x, cp.z)).length();
                            assert!(
                                d_cp >= pad.radius + 15.0,
                                "{arch:?}/{sym:?} pad {i} overlaps CP {} plinth ({d_cp}m)",
                                cp.id
                            );
                        }
                        for (j, other) in map.landing_pads.iter().enumerate() {
                            if i < j {
                                let d = (pp - Vec2::new(other.x, other.z)).length();
                                assert!(
                                    d >= pad.radius + other.radius + 10.0,
                                    "{arch:?}/{sym:?} pads {i} & {j} overlap ({d}m)"
                                );
                            }
                        }
                        let h_pad = map.terrain_height(pad.x, pad.z);
                        assert!((h_pad - pad.target_height).abs() < 0.05);
                    }

                    // Walkable corridors across all archetypes & symmetry modes
                    for c in map.corridors() {
                        for step in 1..10 {
                            let p = c.a.lerp(c.b, (step as f32) / 10.0);
                            assert!(
                                map.terrain_normal(p.x, p.y).y >= 0.78,
                                "{arch:?}/{sym:?} steep corridor slope"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn building_density_and_map_size_cli_parsing_cycling_and_ascii_labels() {
        assert_eq!(BuildingDensity::default(), BuildingDensity::Mixed);
        assert_eq!(MapSize::default(), MapSize::Medium);

        // Full 3-mode density cycle: Outdoor -> Mixed -> Indoor -> Outdoor
        assert_eq!(BuildingDensity::Outdoor.next(), BuildingDensity::Mixed);
        assert_eq!(BuildingDensity::Mixed.next(), BuildingDensity::Indoor);
        assert_eq!(BuildingDensity::Indoor.next(), BuildingDensity::Outdoor);
        assert!(!BuildingDensity::Outdoor.is_indoor());
        assert!(!BuildingDensity::Mixed.is_indoor());
        assert!(BuildingDensity::Indoor.is_indoor());

        // Full MapSize cycle: Small -> Medium -> Large -> Small
        assert_eq!(MapSize::Small.next(), MapSize::Medium);
        assert_eq!(MapSize::Medium.next(), MapSize::Large);
        assert_eq!(MapSize::Large.next(), MapSize::Small);
        assert!(MapSize::Small.outdoor_scale() < MapSize::Medium.outdoor_scale());
        assert!(MapSize::Medium.outdoor_scale() < MapSize::Large.outdoor_scale());

        // Pure uppercase ASCII labels in 32..=95
        for d in BuildingDensity::ALL {
            assert!(!d.label().is_empty());
            assert!(
                d.label().bytes().all(|b| (32..=95).contains(&b)),
                "density label {:?} must be pure uppercase ASCII 32..=95",
                d.label()
            );
            assert_eq!(BuildingDensity::from_cli_str(d.cli_key()), Some(d));
        }
        for sz in MapSize::ALL {
            assert!(!sz.label().is_empty());
            assert!(sz.label().bytes().all(|b| (32..=95).contains(&b)));
            assert_eq!(MapSize::from_cli_str(sz.cli_key()), Some(sz));
        }
        assert_eq!(BuildingDensity::Outdoor.label(), "OUTDOOR");
        assert_eq!(BuildingDensity::Mixed.label(), "MIXED");
        assert_eq!(BuildingDensity::Indoor.label(), "INDOOR");
        assert_eq!(MapSize::Small.label(), "SMALL");
        assert_eq!(MapSize::Medium.label(), "MEDIUM");
        assert_eq!(MapSize::Large.label(), "LARGE");

        // All documented CLI aliases (case-insensitive)
        for s in ["outdoor", "open", "sparse", "LOW", "field"] {
            assert_eq!(
                BuildingDensity::from_cli_str(s),
                Some(BuildingDensity::Outdoor)
            );
        }
        for s in ["mixed", "normal", "standard", "DEFAULT", "Medium", "hybrid"] {
            assert_eq!(
                BuildingDensity::from_cli_str(s),
                Some(BuildingDensity::Mixed)
            );
        }
        for s in ["indoor", "base", "interior", "dense", "urban", "CQC"] {
            assert_eq!(
                BuildingDensity::from_cli_str(s),
                Some(BuildingDensity::Indoor)
            );
        }
        for s in ["s", "small", "SM", "compact"] {
            assert_eq!(MapSize::from_cli_str(s), Some(MapSize::Small));
        }
        for s in ["m", "med", "MEDIUM", "standard"] {
            assert_eq!(MapSize::from_cli_str(s), Some(MapSize::Medium));
        }
        for s in ["l", "lg", "LARGE", "big"] {
            assert_eq!(MapSize::from_cli_str(s), Some(MapSize::Large));
        }
        assert_eq!(BuildingDensity::from_cli_str(""), None);
        assert_eq!(BuildingDensity::from_cli_str("megacity"), None);
        assert_eq!(MapSize::from_cli_str("colossal"), None);
    }

    #[test]
    fn compact_map_spans_and_cp_counts_match_prd043() {
        let targets: [(MapSize, f32, f32, usize, usize); 3] = [
            (MapSize::Small, 180.0, 240.0, 3, 4),
            (MapSize::Medium, 280.0, 360.0, 4, 6),
            (MapSize::Large, 420.0, 520.0, 5, 8),
        ];
        for (sz, min_span, max_span, min_cp, max_cp) in targets {
            for k in 0..32u64 {
                let seed = 42 + k * 7919 + (sz as u64) * 31;
                let map = MapSpec::generate(
                    seed,
                    MapOverrides {
                        map_size: Some(sz),
                        ..MapOverrides::default()
                    },
                );
                assert!(
                    (min_cp..=max_cp).contains(&map.cp_count),
                    "{sz:?} seed {seed}: cp_count {} outside {min_cp}..={max_cp}",
                    map.cp_count
                );
                let mut span = 0.0f32;
                let cps = map.cps();
                for i in 0..cps.len() {
                    for j in (i + 1)..cps.len() {
                        let d =
                            ((cps[i].x - cps[j].x).powi(2) + (cps[i].z - cps[j].z).powi(2)).sqrt();
                        span = span.max(d);
                    }
                }
                assert!(
                    (min_span..=max_span).contains(&span),
                    "{sz:?} seed {seed}: CP span {span:.1}m outside {min_span}..={max_span}m"
                );
                // Space / orbit altitudes remain completely untouched
                assert!((map.orbital.vanguard_pos.y - CRUISER_ALTITUDE_Y).abs() < 200.0);
                assert!((map.orbital.dominion_pos.y - CRUISER_ALTITUDE_Y).abs() < 200.0);
            }
        }
    }

    #[test]
    fn lighting_mood_adjusts_sun_and_sky_with_readable_night_floor_and_leaves_default_unchanged() {
        for biome in BiomeId::ALL {
            let base = MapSpec::generate(
                4242 + biome as u64,
                MapOverrides {
                    biome: Some(biome),
                    ..MapOverrides::default()
                },
            );
            assert!(base.lighting_mood.is_none());
            assert!(!base.city_skyline);
            let bdef = biome.def();
            assert_eq!(base.sun_color, bdef.sun_color);
            assert_eq!(
                base.biome_uniforms(),
                [
                    bdef.sky_zenith,
                    bdef.sky_horizon,
                    bdef.ground_pole,
                    bdef.planet_ocean
                ]
            );

            let day = MapSpec::generate(
                4242 + biome as u64,
                MapOverrides {
                    biome: Some(biome),
                    lighting_mood: Some(LightingMood::Day),
                    ..MapOverrides::default()
                },
            );
            let dusk = MapSpec::generate(
                4242 + biome as u64,
                MapOverrides {
                    biome: Some(biome),
                    lighting_mood: Some(LightingMood::Dusk),
                    ..MapOverrides::default()
                },
            );
            let night = MapSpec::generate(
                4242 + biome as u64,
                MapOverrides {
                    biome: Some(biome),
                    lighting_mood: Some(LightingMood::Night),
                    ..MapOverrides::default()
                },
            );

            // Day has strictly higher sun elevation than Dusk and Night
            assert!(
                day.sun_dir.y > dusk.sun_dir.y + 0.15,
                "{biome:?}: day sun_dir.y={} vs dusk={}",
                day.sun_dir.y,
                dusk.sun_dir.y
            );
            assert!(
                day.sun_dir.y > night.sun_dir.y + 0.10,
                "{biome:?}: day sun_dir.y={} vs night={}",
                day.sun_dir.y,
                night.sun_dir.y
            );

            // All `.w` control channels (fog, strata mode, roughness delta, land threshold) stay identical
            for m in [&day, &dusk, &night] {
                let u = m.biome_uniforms();
                assert_eq!(u[0][3], bdef.sky_zenith[3]);
                assert_eq!(u[1][3], bdef.sky_horizon[3]);
                assert_eq!(u[2][3], bdef.ground_pole[3]);
                assert_eq!(u[3][3], bdef.planet_ocean[3]);
            }

            // Sky ambient luminance scales down cleanly Day -> Night while maintaining a readable floor
            let sky_amb = |m: &MapSpec| -> f32 {
                let u = m.biome_uniforms();
                let r = u[0][0] * 0.64 + u[1][0] * 0.42;
                let g = u[0][1] * 0.64 + u[1][1] * 0.42;
                let b = u[0][2] * 0.64 + u[1][2] * 0.42;
                0.2126 * r + 0.7152 * g + 0.0722 * b
            };
            let amb_day = sky_amb(&day);
            let amb_night = sky_amb(&night);
            assert!(
                amb_day > amb_night * 1.6,
                "{biome:?}: expected Day ambient {amb_day:.3} > Night {amb_night:.3}"
            );
            assert!(
                amb_night >= 0.05,
                "{biome:?}: Night ambient {amb_night:.3} dropped below readable combat floor"
            );
            assert!(
                night.sun_color[2] >= 0.78 && night.sun_color[0] >= 0.50,
                "{biome:?}: Night moonlight {:?} too dark",
                night.sun_color
            );
        }
    }

    #[test]
    fn city_skyline_expands_paved_concrete_across_cp_plazas_and_corridors_only_when_enabled() {
        let base = MapSpec::generate(
            777,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                archetype: Some(MapArchetype::CanyonCitadel),
                building_density: Some(BuildingDensity::Mixed),
                map_size: Some(MapSize::Medium),
                ..MapOverrides::default()
            },
        );
        let city = MapSpec::generate(
            777,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                archetype: Some(MapArchetype::CanyonCitadel),
                building_density: Some(BuildingDensity::Mixed),
                map_size: Some(MapSize::Medium),
                city_skyline: true,
                ..MapOverrides::default()
            },
        );

        // CP plaza apron at `0.90 * flat_radius` is 100% paved concrete (`w[3] == 1.0`) in city mode
        for cp in city.cps() {
            let r = cp.flat_radius * 0.90;
            let w_city = city.terrain_biome_weights(cp.x + r, cp.z);
            let w_base = base.terrain_biome_weights(cp.x + r, cp.z);
            assert!(
                w_city[3] >= 0.99,
                "CP {} plaza rim concrete weight {} < 0.99",
                cp.id,
                w_city[3]
            );
            assert!(
                w_city[3] > w_base[3] + 0.5,
                "CP {} city concrete {} should strongly exceed default skirmish {}",
                cp.id,
                w_city[3],
                w_base[3]
            );
        }

        // Corridor boulevard midpoints within `0.70 * half_width` are paved concrete (`w[3] == 1.0`)
        assert!(city.corridor_count > 0);
        for c in city.corridors() {
            let mid = c.a.lerp(c.b, 0.5);
            let dir = (c.b - c.a).normalize_or_zero();
            let side = Vec2::new(-dir.y, dir.x) * (c.half_width * 0.70);
            let pt = mid + side;
            let w_city = city.terrain_biome_weights(pt.x, pt.y);
            assert!(
                w_city[3] >= 0.99,
                "corridor boulevard concrete weight {} < 0.99",
                w_city[3]
            );
        }
    }
}
