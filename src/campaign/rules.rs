//! Pure, unit-testable Galactic Campaign rules, economy, AI escalation, flagship battle-scar
//! field-patching, purchases, and battle launch modifier builder (PRD 069 Section 4).

use crate::campaign::CampaignState;
use crate::campaign::galaxy::{LightingMood, MAX_PLANETS, PlanetOwner, PlanetPerk, PlanetTier};
use crate::terrain_math::{MapOverrides, OwnershipRegime};
use crate::types::{Faction, WeaponVariant};
use crate::world::{CapitalShip, MAX_BONUS_AI_PER_SIDE, roster_for_size};

/// Flagship subsystem bit indices matching `CapitalShip::subsystems` (`src/world/entities.rs`).
pub const SUB_SHIELD_GEN: u8 = 1 << 0;
pub const SUB_BRIDGE: u8 = 1 << 1;
pub const SUB_ENGINES: u8 = 1 << 2;
pub const SUB_TURRETS: u8 = 1 << 3;
pub const SUB_ALL_MASK: u8 = 0b1111;

/// Permanent progression unlock flags stored in `CampaignState::unlock_mask`.
pub const UNLOCK_JET: u8 = 1 << 0;
pub const UNLOCK_ELITE: u8 = 1 << 1;

/// Base War Credit (`CR`) costs for bay repairs, permanent licenses, mastery, and fleet orders.
pub const COST_SUBSYSTEM_REPAIR: u32 = 75;
pub const COST_HULL_REPAIR: u32 = 100;
pub const HULL_REPAIR_GAIN: f32 = 0.35;
pub const COST_JET_LICENSE: u32 = 350;
pub const COST_ELITE_LICENSE: u32 = 600;
pub const COST_MK2_MASTERY: u32 = 250;
pub const COST_ORDER_REINFORCEMENTS: u32 = 150;
pub const COST_ORDER_ORBITAL_BARRAGE: u32 = 175;
pub const COST_ORDER_COVERT_SABOTAGE: u32 = 200;

/// Campaign difficulty presets.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CampaignDiff {
    Recruit = 0,
    #[default]
    Standard = 1,
    Veteran = 2,
}

impl CampaignDiff {
    pub const ALL: [Self; 3] = [Self::Recruit, Self::Standard, Self::Veteran];

    #[inline]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Recruit),
            1 => Some(Self::Standard),
            2 => Some(Self::Veteran),
            _ => None,
        }
    }

    #[inline]
    pub const fn next(self) -> Self {
        Self::ALL[((self as usize) + 1) % Self::ALL.len()]
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Recruit => "RECRUIT",
            Self::Standard => "STANDARD",
            Self::Veteran => "VETERAN",
        }
    }

    #[inline]
    pub const fn starting_credit_bonus(self) -> u32 {
        match self {
            Self::Recruit => 150,
            Self::Standard | Self::Veteran => 0,
        }
    }

    #[inline]
    pub const fn enemy_ticket_offset(self) -> i32 {
        match self {
            Self::Recruit => -20,
            Self::Standard => 0,
            Self::Veteran => 25,
        }
    }

    /// Applies Recruit `0.75x` repair discount while keeping integer math exact (`75 -> 56`, `100 -> 75`).
    #[inline]
    pub const fn repair_cost(self, base: u32) -> u32 {
        match self {
            Self::Recruit => (base * 3) / 4,
            Self::Standard | Self::Veteran => base,
        }
    }
}

/// Single-battle Fleet Order bitflags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FleetOrders(pub u8);

impl FleetOrders {
    pub const NONE: Self = Self(0);
    pub const REINFORCEMENTS: u8 = 1 << 0;
    pub const ORBITAL_BARRAGE: u8 = 1 << 1;
    pub const COVERT_SABOTAGE: u8 = 1 << 2;
    pub const ALL_MASK: u8 = Self::REINFORCEMENTS | Self::ORBITAL_BARRAGE | Self::COVERT_SABOTAGE;

    #[inline]
    pub const fn from_bits_truncate(bits: u8) -> Self {
        Self(bits & Self::ALL_MASK)
    }

    #[inline]
    pub const fn bits(self) -> u8 {
        self.0 & Self::ALL_MASK
    }

    #[inline]
    pub const fn contains(self, flag: u8) -> bool {
        (self.0 & flag) != 0
    }

    #[inline]
    pub fn insert(&mut self, flag: u8) {
        self.0 |= flag & Self::ALL_MASK;
    }

    #[inline]
    pub fn clear(&mut self) {
        self.0 = 0;
    }

    #[inline]
    pub const fn cost_for(flag: u8) -> Option<u32> {
        match flag {
            Self::REINFORCEMENTS => Some(COST_ORDER_REINFORCEMENTS),
            Self::ORBITAL_BARRAGE => Some(COST_ORDER_ORBITAL_BARRAGE),
            Self::COVERT_SABOTAGE => Some(COST_ORDER_COVERT_SABOTAGE),
            _ => None,
        }
    }
}

/// Persisted flagship hull integrity and destroyed subsystem bitmask (`[ShieldGen, Bridge, Engines, Turrets]`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlagshipStatus {
    pub hull_frac: f32,
    pub offline_sub_mask: u8,
}

impl Default for FlagshipStatus {
    fn default() -> Self {
        Self {
            hull_frac: 1.0,
            offline_sub_mask: 0,
        }
    }
}

impl FlagshipStatus {
    #[inline]
    pub const fn full() -> Self {
        Self {
            hull_frac: 1.0,
            offline_sub_mask: 0,
        }
    }

    #[inline]
    pub fn hull_pct(self) -> u8 {
        (self.hull_frac.clamp(0.0, 1.0) * 100.0).round() as u8
    }

    #[inline]
    pub fn has_scars(self) -> bool {
        self.hull_frac < 0.995 || (self.offline_sub_mask & SUB_ALL_MASK) != 0
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CampaignEndState {
    #[default]
    Ongoing = 0,
    Victory = 1,
    Defeat = 2,
}

/// Outcome snapshot reported when a campaign battle ends (Victory, Defeat, or Mid-Battle Retreat).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BattleOutcome {
    pub planet_idx: u8,
    pub site_idx: u8,
    pub player_won: bool,
    pub retreated: bool,
    pub player_score: u32,
    pub player_flagship_end: FlagshipStatus,
    pub enemy_flagship_end: FlagshipStatus,
    pub enemy_flagship_crippled: bool,
    pub player_flagship_crippled: bool,
}

/// Structured summary rendered in the 1-panel post-battle debrief before launching back to orbit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PostBattleReport {
    pub planet_idx: u8,
    pub site_idx: u8,
    pub player_won: bool,
    pub retreated: bool,
    pub was_defense: bool,
    pub supply_cr: u32,
    pub bounty_cr: u32,
    pub capture_bonus_cr: u32,
    pub cripple_bonus_cr: u32,
    pub defense_bonus_cr: u32,
    pub salvage_cr: u32,
    pub total_cr: u32,
    pub planet_captured: bool,
    pub site_captured: bool,
    pub shipyard_repaired_hull: f32,
    pub shipyard_repaired_sub: bool,
    pub lost_undefended_node: Option<u8>,
    pub new_defense_node: Option<u8>,
    pub end_state: CampaignEndState,
}

/// Fully computed launch parameters handed to `Simulation` when dropping into a campaign site.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CampaignBattleSetup {
    pub planet_idx: u8,
    pub site_idx: u8,
    pub battle_seed: u64,
    pub map_overrides: MapOverrides,
    pub city_skyline: bool,
    pub mood: LightingMood,
    pub frontline_mode: OwnershipRegime,
    pub player_starting_tickets: i32,
    pub enemy_starting_tickets: i32,
    pub player_ticket_delta: i32,
    pub enemy_ticket_delta: i32,
    pub unlocked_jet: bool,
    pub unlocked_elite: bool,
    pub mk2_mask: u8,
    pub weapon_variants: [WeaponVariant; 6],
    pub player_flagship: FlagshipStatus,
    pub enemy_flagship: FlagshipStatus,
    pub cp_bias: i8,
    pub ai_tier: u8,
    pub ai_bonus_slots: usize,
    pub is_defense: bool,
    pub operational_momentum: bool,
}

/// Applies the free crew field-patch floor before battle or after crippling:
/// - `hull_frac >= 0.50`
/// - max `2` subsystems offline simultaneously, patching `Engines` and `Turrets` first so ship
///   weapons stay playable while `Bridge` / `ShieldGenerator` drama stays readable.
#[inline(never)]
pub fn field_patch_flagship(status: &mut FlagshipStatus) {
    status.hull_frac = status.hull_frac.clamp(0.50, 1.0);
    status.offline_sub_mask &= SUB_ALL_MASK;
    const PATCH_ORDER: [u8; 4] = [SUB_ENGINES, SUB_TURRETS, SUB_SHIELD_GEN, SUB_BRIDGE];
    for bit in PATCH_ORDER {
        if status.offline_sub_mask.count_ones() <= 2 {
            break;
        }
        status.offline_sub_mask &= !bit;
    }
}

/// Applies persisted campaign flagship hull/subsystem battle scars onto a freshly spawned
/// `CapitalShip` without triggering frame-1 `lost_mask` alerts/explosions or ticket shock
/// (PRD 069 Section 6.4).
#[inline(never)]
pub fn apply_campaign_flagship_state(ship: &mut CapitalShip, mut status: FlagshipStatus) {
    field_patch_flagship(&mut status);
    debug_assert!(status.offline_sub_mask.count_ones() <= 2);
    ship.hull = ship.max_hull * status.hull_frac.clamp(0.50, 1.0);
    ship.destroyed_notified = false;
    let mut alive_mask = 0u8;
    for (i, sub) in ship.subsystems.iter_mut().enumerate() {
        if (status.offline_sub_mask & (1u8 << i)) != 0 {
            sub.health = 0.0;
            sub.destroyed = true;
        } else {
            alive_mask |= 1u8 << i;
        }
    }
    ship.prev_sub_alive_mask = alive_mask;
    if (status.offline_sub_mask & SUB_SHIELD_GEN) != 0 {
        ship.shield = 0.0;
    }
}

/// Adventurer drop-readiness rule (PRD 069 Section 3.3):
/// - Any active `defense_node` flashpoint is immediately drop-ready.
/// - Any `Neutral` world is immediately drop-ready.
/// - Any enemy world connected to friendly territory (or within 1 hop of the front, i.e. BFS
///   distance `<= 2` from any friendly world) is immediately drop-ready.
/// - The Enemy Homeworld unlocks once at least one adjacent world is friendly OR `>= 50%` of
///   the sector is friendly.
#[inline(never)]
pub fn is_planet_drop_ready(state: &CampaignState, node_idx: usize) -> bool {
    let n = state.galaxy.planet_count as usize;
    if node_idx >= n {
        return false;
    }
    if state.defense_node == Some(node_idx as u8) {
        return true;
    }
    let player_owner = state.player_owner();
    let owner = state.owners[node_idx];
    if owner == player_owner {
        return false;
    }
    if owner == PlanetOwner::Neutral {
        return true;
    }

    // Enemy-owned world
    let planet = &state.galaxy.planets[node_idx];
    let adj_friendly = (0..n).any(|i| planet.is_adjacent(i) && state.owners[i] == player_owner);
    if node_idx as u8 == state.enemy_homeworld() {
        return adj_friendly || state.count_owned(player_owner) * 2 >= n;
    }
    if adj_friendly {
        return true;
    }
    // Within 1 hop of the front: adjacent to any planet that is itself adjacent to friendly territory
    (0..n).any(|mid| {
        planet.is_adjacent(mid)
            && (0..n).any(|f| {
                state.galaxy.planets[mid].is_adjacent(f) && state.owners[f] == player_owner
            })
    })
}

/// Friendly World Landing / Patrol eligibility (PRD 070):
/// Returns `true` for any friendly owned world not currently under an active distress raid.
#[inline]
pub fn is_planet_patrol_ready(state: &CampaignState, node_idx: usize) -> bool {
    let n = state.galaxy.planet_count as usize;
    if node_idx >= n {
        return false;
    }
    state.owners[node_idx] == state.player_owner() && state.defense_node != Some(node_idx as u8)
}

/// Progress-normalized AI escalation tier (`0..=3`) based on `p = player_planets / N`.
#[inline]
pub fn compute_ai_tier(
    player_planets: usize,
    total_planets: usize,
    diff: CampaignDiff,
    is_enemy_homeworld: bool,
) -> u8 {
    if is_enemy_homeworld {
        return 3;
    }
    let p = (player_planets as f32) / (total_planets.max(1) as f32);
    match diff {
        CampaignDiff::Veteran => {
            if p < 0.15 {
                0
            } else if p < 0.35 {
                1
            } else if p < 0.55 {
                2
            } else {
                3
            }
        }
        CampaignDiff::Recruit | CampaignDiff::Standard => {
            if p < 0.25 {
                0
            } else if p < 0.45 {
                1
            } else if p < 0.65 {
                2
            } else {
                3
            }
        }
    }
}

/// Deterministically selects the enemy's next planned frontier raid target (used both for live
/// flashpoints and for the `SensorRelay` preview stored in `state.ai_target_node`).
#[inline(never)]
pub fn pick_ai_raid_target(state: &CampaignState) -> Option<u8> {
    let n = state.galaxy.planet_count as usize;
    if n == 0 {
        return None;
    }
    let player_owner = state.player_owner();
    let enemy_owner = state.enemy_owner();
    let player_home = state.player_homeworld() as usize;
    let enemy_home = state.enemy_homeworld() as usize;

    let enemy_has_worlds = (0..n).any(|i| state.owners[i] == enemy_owner);
    if !enemy_has_worlds {
        return None;
    }
    let player_worlds = state.count_owned(player_owner);
    if player_worlds == 0 {
        return None;
    }

    let mut best: Option<(u8, u8, u8, u8, usize)> = None;
    for i in 0..n {
        if state.owners[i] != player_owner {
            continue;
        }
        if state.defense_immune_node == Some(i as u8) {
            continue;
        }
        let adj_enemy = (0..n)
            .any(|j| state.galaxy.planets[i].is_adjacent(j) && state.owners[j] == enemy_owner);
        // Only target player Homeworld if enemy is adjacent OR player holds no other worlds
        if i == player_home && !adj_enemy && player_worlds > 1 {
            continue;
        }
        let adj_pen = if adj_enemy { 0u8 } else { 1u8 };
        let home_pen = if i == player_home { 1u8 } else { 0u8 };
        let tier_pen = match state.galaxy.planets[i].tier {
            PlanetTier::Frontier => 0u8,
            PlanetTier::Core => 1u8,
            PlanetTier::Homeworld => 2u8,
        };
        let hops = state
            .galaxy
            .bfs_distance(enemy_home as u8, i as u8)
            .unwrap_or(u8::MAX);
        // Deterministic rotation bias by turn so raids don't always pick the exact same index
        let tie = (i + state.turn as usize) % n;
        let rank = (adj_pen, home_pen, tier_pen, hops, tie);
        let better = match best {
            None => true,
            Some(prev) => rank < prev,
        };
        if better {
            best = Some(rank);
        }
    }

    best.map(|(_, _, _, _, tie)| {
        // Recover index from rank (re-scan to match exact rank cleanly)
        let mut chosen = 0u8;
        for i in 0..n {
            if ((i + state.turn as usize) % n) == tie && state.owners[i] == player_owner {
                chosen = i as u8;
                break;
            }
        }
        chosen
    })
}

#[inline]
fn is_valid_raid_target(state: &CampaignState, node: u8) -> bool {
    let n = state.galaxy.planet_count as usize;
    let idx = node as usize;
    if idx >= n {
        return false;
    }
    if state.owners[idx] != state.player_owner() {
        return false;
    }
    if state.defense_immune_node == Some(node) {
        return false;
    }
    let player_home = state.player_homeworld() as usize;
    if idx == player_home {
        let adj_enemy = (0..n).any(|j| {
            state.galaxy.planets[idx].is_adjacent(j) && state.owners[j] == state.enemy_owner()
        });
        if !adj_enemy && state.count_owned(state.player_owner()) > 1 {
            return false;
        }
    }
    true
}

/// Evaluates campaign victory/defeat conditions (PRD 069 Section 4.2):
/// - **Win:** Enemy Homeworld captured OR `>= 75%` of all worlds friendly.
/// - **Loss:** Player Homeworld lost with `0` other worlds held (*Veteran*: lost at all).
#[inline]
pub fn evaluate_end_state(state: &CampaignState) -> CampaignEndState {
    let n = state.galaxy.planet_count as usize;
    if n == 0 {
        return CampaignEndState::Ongoing;
    }
    let player_owner = state.player_owner();
    let enemy_home = state.enemy_homeworld() as usize;
    let player_home = state.player_homeworld() as usize;
    let player_worlds = state.count_owned(player_owner);

    if state.owners[enemy_home] == player_owner || player_worlds * 4 >= n * 3 {
        return CampaignEndState::Victory;
    }

    if state.owners[player_home] != player_owner
        && (state.diff == CampaignDiff::Veteran || player_worlds == 0)
    {
        return CampaignEndState::Defeat;
    }

    CampaignEndState::Ongoing
}

/// Computes passive supply income for all currently held friendly worlds + Refinery perks,
/// clamped to `state.galaxy.size_class.passive_supply_cap()`.
#[inline]
pub fn compute_passive_supply_cr(state: &CampaignState) -> u32 {
    let n = state.galaxy.planet_count as usize;
    let player_owner = state.player_owner();
    let mut sum = 0u32;
    for i in 0..n {
        if state.owners[i] == player_owner {
            let p = &state.galaxy.planets[i];
            sum = sum.saturating_add(p.tier.supply_value());
            if p.perk == Some(PlanetPerk::Refinery) {
                sum = sum.saturating_add(80);
            }
        }
    }
    sum.min(state.galaxy.size_class.passive_supply_cap())
}

/// Resolves a completed (or retreated) campaign battle, updating territory, `SITE_MASK`, War
/// Credits (`CR`), flagship scars, Shipyard auto-repair, AI escalation, frontier flashpoint
/// scheduling, and Win/Loss state — with ZERO forced skip-turn drydock lockouts!
#[inline(never)]
pub fn resolve_battle_outcome(
    state: &mut CampaignState,
    outcome: BattleOutcome,
) -> PostBattleReport {
    let n = state.galaxy.planet_count as usize;
    let p_idx = (outcome.planet_idx as usize).min(n.saturating_sub(1));
    let player_owner = state.player_owner();
    let enemy_owner = state.enemy_owner();
    let was_defense = state.defense_node == Some(outcome.planet_idx);

    state.turn = state.turn.saturating_add(1);
    state.pending_orders.clear();
    state.active_battle = None;

    // 1. If a DIFFERENT planet had an active distress raid, it falls undefended!
    let mut lost_undefended_node = None;
    if let Some(def_node) = state.defense_node
        && def_node != outcome.planet_idx
        && (def_node as usize) < n
    {
        state.owners[def_node as usize] = enemy_owner;
        state.site_masks[def_node as usize] = 0;
        state.defense_node = None;
        lost_undefended_node = Some(def_node);
    }

    // 2. Flagship battle scars & crippling (zero forced skip-turn lockout!)
    state.player_flagship = outcome.player_flagship_end;
    state.enemy_flagship = outcome.enemy_flagship_end;

    let player_crippled =
        outcome.player_flagship_crippled || state.player_flagship.hull_frac <= 0.0;
    let enemy_crippled = outcome.enemy_flagship_crippled || state.enemy_flagship.hull_frac <= 0.0;

    field_patch_flagship(&mut state.player_flagship);
    if enemy_crippled {
        field_patch_flagship(&mut state.enemy_flagship);
        state.ai_cooldown = state.ai_cooldown.saturating_add(1).min(4);
    }

    // 3. Battle victory vs. defeat/retreat territory & CR payout
    let mut supply_cr = 0u32;
    let mut bounty_cr = 0u32;
    let mut capture_bonus_cr = 0u32;
    let mut cripple_bonus_cr = 0u32;
    let mut defense_bonus_cr = 0u32;
    let mut salvage_cr = 0u32;
    let mut planet_captured = false;
    let mut site_captured = false;

    // Clear stale defense immunity from prior turn; re-arm below if this battle was a successful defense
    state.defense_immune_node = None;

    if outcome.player_won && !outcome.retreated {
        state.player_node = outcome.planet_idx;
        if was_defense {
            state.defense_node = None;
            state.defense_immune_node = Some(outcome.planet_idx);
            defense_bonus_cr = 75;
        } else {
            let site_count = state.galaxy.planets[p_idx].site_count.max(1);
            let s_bit = 1u8 << outcome.site_idx.min(site_count - 1);
            state.site_masks[p_idx] |= s_bit;
            site_captured = true;

            let full_mask = (1u8 << site_count) - 1;
            if (state.site_masks[p_idx] & full_mask) == full_mask {
                state.owners[p_idx] = player_owner;
                state.site_masks[p_idx] = 0;
                state.fortified_mask &= !(1u32 << p_idx);
                planet_captured = true;
                capture_bonus_cr = 100;
            }
        }

        supply_cr = compute_passive_supply_cr(state);
        bounty_cr = (outcome.player_score / 4).min(220);
        if enemy_crippled {
            cripple_bonus_cr = 120;
        }
    } else {
        // Normal defeat or mid-battle retreat: break orbit to nearest friendly world, keep salvage CR
        if was_defense {
            state.owners[p_idx] = enemy_owner;
            state.site_masks[p_idx] = 0;
            state.defense_node = None;
        }
        state.player_node = state.nearest_friendly_node(outcome.planet_idx);
        salvage_cr = (outcome.player_score / 6).max(100);
    }

    let total_cr = supply_cr
        .saturating_add(bounty_cr)
        .saturating_add(capture_bonus_cr)
        .saturating_add(cripple_bonus_cr)
        .saturating_add(defense_bonus_cr)
        .saturating_add(salvage_cr);
    state.credits = state.credits.saturating_add(total_cr);

    // 4. Shipyard auto-repair (+25% hull + 1 offline subsystem after every battle)
    let mut shipyard_repaired_hull = 0.0f32;
    let mut shipyard_repaired_sub = false;
    if state.player_has_perk(PlanetPerk::Shipyard) {
        let before_hull = state.player_flagship.hull_frac;
        state.player_flagship.hull_frac = (before_hull + 0.25).min(1.0);
        shipyard_repaired_hull = state.player_flagship.hull_frac - before_hull;
        // Repair 1 offline subsystem (prioritizing Bridge/ShieldGen drama first, then any set bit)
        for bit in [SUB_BRIDGE, SUB_SHIELD_GEN, SUB_ENGINES, SUB_TURRETS] {
            if (state.player_flagship.offline_sub_mask & bit) != 0 {
                state.player_flagship.offline_sub_mask &= !bit;
                shipyard_repaired_sub = true;
                break;
            }
        }
    }

    // 5. Evaluate campaign Win / Loss
    let end_state = evaluate_end_state(state);
    state.end_state = end_state;

    // 6. Progress-normalized AI escalation, Large mid-game pulse & frontier flashpoints
    let mut new_defense_node = None;
    if end_state == CampaignEndState::Ongoing {
        let player_worlds = state.count_owned(player_owner);
        state.ai_tier = compute_ai_tier(player_worlds, n, state.diff, false);

        // Large-sector mid-game AI pulse: every 4 battles fortify 1 AI Frontier world
        if state.galaxy.size_class.has_midgame_ai_pulse() && state.turn.is_multiple_of(4) {
            for i in 0..n {
                if state.owners[i] == enemy_owner
                    && state.galaxy.planets[i].tier == PlanetTier::Frontier
                    && (state.fortified_mask & (1u32 << i)) == 0
                {
                    state.fortified_mask |= 1u32 << i;
                    break;
                }
            }
        }

        // Max 1 active defense flashpoint at a time
        if state.defense_node.is_none() {
            let opportunistic_raid = player_crippled && !enemy_crippled;
            let trigger_raid = if opportunistic_raid {
                true
            } else if state.ai_cooldown > 0 {
                state.ai_cooldown -= 1;
                false
            } else {
                true
            };

            if trigger_raid {
                let target = state
                    .ai_target_node
                    .filter(|&t| is_valid_raid_target(state, t))
                    .or_else(|| pick_ai_raid_target(state));
                if let Some(t) = target {
                    state.defense_node = Some(t);
                    state.enemy_node = t;
                    state.ai_cooldown = state.galaxy.size_class.ai_raid_cooldown();
                    new_defense_node = Some(t);
                }
            }
        }

        // Keep Sensor Relay preview populated with the next planned raid target
        state.ai_target_node = pick_ai_raid_target(state);
    } else {
        state.defense_node = None;
        state.ai_target_node = None;
    }

    let report = PostBattleReport {
        planet_idx: outcome.planet_idx,
        site_idx: outcome.site_idx,
        player_won: outcome.player_won,
        retreated: outcome.retreated,
        was_defense,
        supply_cr,
        bounty_cr,
        capture_bonus_cr,
        cripple_bonus_cr,
        defense_bonus_cr,
        salvage_cr,
        total_cr,
        planet_captured,
        site_captured,
        shipyard_repaired_hull,
        shipyard_repaired_sub,
        lost_undefended_node,
        new_defense_node,
        end_state,
    };

    state.last_report = Some(report);
    state.dirty = true;
    report
}

// ============================================================================
// Bay Purchases & Fleet Orders (Flat Prices, Recruit 0.75x Repair Scaling)
// ============================================================================

/// Repairs one offline subsystem (`SUB_SHIELD_GEN` / `SUB_BRIDGE` / `SUB_ENGINES` / `SUB_TURRETS`).
#[inline(never)]
pub fn buy_subsystem_repair(state: &mut CampaignState, sub_bit: u8) -> bool {
    if (sub_bit & !SUB_ALL_MASK) != 0 || sub_bit.count_ones() != 1 {
        return false;
    }
    if (state.player_flagship.offline_sub_mask & sub_bit) == 0 {
        return false;
    }
    let cost = state.diff.repair_cost(COST_SUBSYSTEM_REPAIR);
    if state.credits < cost {
        return false;
    }
    state.credits -= cost;
    state.player_flagship.offline_sub_mask &= !sub_bit;
    state.dirty = true;
    true
}

/// Repairs flagship hull by `+35%` (clamped at `100%`).
#[inline(never)]
pub fn buy_hull_repair(state: &mut CampaignState) -> bool {
    if state.player_flagship.hull_frac >= 0.999 {
        return false;
    }
    let cost = state.diff.repair_cost(COST_HULL_REPAIR);
    if state.credits < cost {
        return false;
    }
    state.credits -= cost;
    state.player_flagship.hull_frac = (state.player_flagship.hull_frac + HULL_REPAIR_GAIN).min(1.0);
    state.dirty = true;
    true
}

/// Permanently unlocks the `Jet` trooper class across all campaign battles (`350 CR`).
#[inline(never)]
pub fn buy_jet_license(state: &mut CampaignState) -> bool {
    if state.has_jet_license() || state.credits < COST_JET_LICENSE {
        return false;
    }
    state.credits -= COST_JET_LICENSE;
    state.unlock_mask |= UNLOCK_JET;
    state.dirty = true;
    true
}

/// Permanently unlocks the faction elite (`Aegis` / `Infiltrator`) class (`600 CR`).
#[inline(never)]
pub fn buy_elite_license(state: &mut CampaignState) -> bool {
    if state.has_elite_license() || state.credits < COST_ELITE_LICENSE {
        return false;
    }
    state.credits -= COST_ELITE_LICENSE;
    state.unlock_mask |= UNLOCK_ELITE;
    state.dirty = true;
    true
}

/// Permanently unlocks the `MK II` (`250` mastery pts) floor for `class_slot` (`0..6`, `250 CR`).
/// `MK III ELITE` (`600` pts) always remains a live in-battle earn.
#[inline(never)]
pub fn buy_mk2_mastery(state: &mut CampaignState, class_slot: usize) -> bool {
    if class_slot >= 6 {
        return false;
    }
    let bit = 1u8 << class_slot;
    if (state.mk2_mask & bit) != 0 || state.credits < COST_MK2_MASTERY {
        return false;
    }
    state.credits -= COST_MK2_MASTERY;
    state.mk2_mask |= bit;
    state.dirty = true;
    true
}

/// Purchases a single-battle Fleet Order (`REINFORCEMENTS`, `ORBITAL_BARRAGE`, `COVERT_SABOTAGE`).
#[inline(never)]
pub fn buy_fleet_order(state: &mut CampaignState, order_bit: u8) -> bool {
    let Some(cost) = FleetOrders::cost_for(order_bit) else {
        return false;
    };
    if state.pending_orders.contains(order_bit) || state.credits < cost {
        return false;
    }
    state.credits -= cost;
    state.pending_orders.insert(order_bit);
    state.dirty = true;
    true
}

// ============================================================================
// Campaign Battle Launch Modifier Builder
// ============================================================================

/// Builds the complete battle launch setup for `(planet_idx, site_idx)`, combining terrain
/// overrides, planet perks, Operational Momentum, AI escalation, Fleet Orders, and field-patched
/// flagship states.
#[inline(never)]
pub fn build_battle_setup(
    state: &CampaignState,
    planet_idx: usize,
    site_idx: usize,
) -> Option<CampaignBattleSetup> {
    let n = state.galaxy.planet_count as usize;
    if planet_idx >= n {
        return None;
    }
    let planet = &state.galaxy.planets[planet_idx];
    if site_idx >= planet.site_count as usize {
        return None;
    }
    let site = &planet.sites[site_idx];
    let is_defense = state.defense_node == Some(planet_idx as u8);
    let is_enemy_homeworld = planet_idx as u8 == state.enemy_homeworld();
    let operational_momentum = !is_defense && state.is_operational_momentum(planet_idx, site_idx);

    let owner = state.owners[planet_idx];
    let is_fortified = (state.fortified_mask & (1u32 << planet_idx)) != 0;

    let frontline_mode = if is_defense || is_fortified {
        OwnershipRegime::EntrenchedWar
    } else if owner == PlanetOwner::Neutral {
        OwnershipRegime::FrontierScramble
    } else if operational_momentum {
        if (site.battle_seed & 1) == 0 {
            OwnershipRegime::FrontierScramble
        } else {
            OwnershipRegime::OffsetSkirmish
        }
    } else {
        match planet.tier {
            PlanetTier::Homeworld => OwnershipRegime::EntrenchedWar,
            PlanetTier::Core => OwnershipRegime::ContestedFrontline,
            PlanetTier::Frontier => OwnershipRegime::OffsetSkirmish,
        }
    };

    let base_tickets = roster_for_size(site.map_size, site.density.is_indoor()).starting_tickets;
    let player_worlds = state.count_owned(state.player_owner());
    let ai_tier = compute_ai_tier(player_worlds, n, state.diff, is_enemy_homeworld);

    let mut player_delta = 0i32;
    let mut enemy_delta = state.diff.enemy_ticket_offset();

    // Munitions Depot perk: +15% starting tickets on adjacent (or home) battles
    if state.player_has_perk_at_or_adjacent(PlanetPerk::Munitions, planet_idx) {
        player_delta += ((base_tickets as f32) * 0.15).round() as i32;
    }
    // Distress Defense bonus: +25 defender tickets
    if is_defense {
        player_delta += 25;
    }
    // Operational Momentum: -20% enemy defender tickets on Site 2 after capturing Site 1
    if operational_momentum {
        enemy_delta -= ((base_tickets as f32) * 0.20).round() as i32;
    }
    // AI Tier escalation: +15% Core/Homeworld defender tickets at tier >= 2
    if !is_defense
        && ai_tier >= 2
        && matches!(planet.tier, PlanetTier::Core | PlanetTier::Homeworld)
    {
        enemy_delta += ((base_tickets as f32) * 0.15).round() as i32;
    }
    // Single-battle Fleet Orders
    if state.pending_orders.contains(FleetOrders::REINFORCEMENTS) {
        player_delta += 30;
    }
    if state.pending_orders.contains(FleetOrders::ORBITAL_BARRAGE) {
        enemy_delta -= 25;
    }

    let player_starting_tickets = (base_tickets + player_delta).max(60);
    let enemy_starting_tickets = (base_tickets + enemy_delta).max(60);

    let mut player_flagship = state.player_flagship;
    field_patch_flagship(&mut player_flagship);

    let mut enemy_flagship = state.enemy_flagship;
    field_patch_flagship(&mut enemy_flagship);
    if state.pending_orders.contains(FleetOrders::COVERT_SABOTAGE) {
        enemy_flagship.offline_sub_mask |= SUB_SHIELD_GEN;
        // Maintain max-2-offline cap if enemy already had 2 other subs offline
        for bit in [SUB_ENGINES, SUB_TURRETS, SUB_BRIDGE] {
            if enemy_flagship.offline_sub_mask.count_ones() <= 2 {
                break;
            }
            enemy_flagship.offline_sub_mask &= !bit;
        }
    }

    let unlocked_jet = state.has_jet_license() || state.player_has_perk(PlanetPerk::SpecOpsAcademy);
    let unlocked_elite = state.has_elite_license();
    let cp_bias = if state.player_has_perk(PlanetPerk::SensorRelay) {
        1
    } else {
        0
    };

    let map_overrides = MapOverrides {
        biome: Some(planet.biome),
        archetype: if site.density.is_indoor() {
            None
        } else {
            Some(site.archetype_hint)
        },
        symmetry: None,
        weather: None,
        building_density: Some(site.density),
        map_size: Some(site.map_size),
        cp_count: None,
        indoor_layout: if site.density.is_indoor() {
            Some(site.layout_hint)
        } else {
            None
        },
        ownership_regime: Some(frontline_mode),
        player_faction: Some(state.player_faction),
        city_skyline: site.city_skyline,
        lighting_mood: Some(planet.mood),
    };

    // Derive deterministic battle seed salted with turn so replays/defenses stay fresh
    let battle_seed = site
        .battle_seed
        .wrapping_add((state.turn as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));

    Some(CampaignBattleSetup {
        planet_idx: planet_idx as u8,
        site_idx: site_idx as u8,
        battle_seed,
        map_overrides,
        city_skyline: site.city_skyline,
        mood: planet.mood,
        frontline_mode,
        player_starting_tickets,
        enemy_starting_tickets,
        player_ticket_delta: player_delta,
        enemy_ticket_delta: enemy_delta,
        unlocked_jet,
        unlocked_elite,
        mk2_mask: state.mk2_mask,
        weapon_variants: state.weapon_variants,
        player_flagship,
        enemy_flagship,
        cp_bias,
        ai_tier,
        ai_bonus_slots: (ai_tier as usize).min(MAX_BONUS_AI_PER_SIDE),
        is_defense,
        operational_momentum,
    })
}

/// Converts a `CampaignState` starting `mk2_mask` into initial `[u32; 6]` class mastery points
/// (`250` for each unlocked `MK II` slot; `MK III` at `600` remains a live in-battle earn).
#[inline]
pub const fn initial_class_mastery_from_mk2(mk2_mask: u8) -> [u32; 6] {
    [
        if (mk2_mask & (1 << 0)) != 0 { 250 } else { 0 },
        if (mk2_mask & (1 << 1)) != 0 { 250 } else { 0 },
        if (mk2_mask & (1 << 2)) != 0 { 250 } else { 0 },
        if (mk2_mask & (1 << 3)) != 0 { 250 } else { 0 },
        if (mk2_mask & (1 << 4)) != 0 { 250 } else { 0 },
        if (mk2_mask & (1 << 5)) != 0 { 250 } else { 0 },
    ]
}

/// Normalizes playable campaign faction (`Neutral` falls back to `Vanguard`).
#[inline]
pub const fn normalize_player_faction(f: Faction) -> Faction {
    match f {
        Faction::Dominion => Faction::Dominion,
        Faction::Vanguard | Faction::Neutral => Faction::Vanguard,
    }
}

/// Helper to pack 2-bit per-planet ownership into a 48-bit `u64` bitfield.
#[inline]
pub fn pack_owned_mask(owners: &[PlanetOwner; MAX_PLANETS], count: usize) -> u64 {
    let mut mask = 0u64;
    for (i, &owner) in owners.iter().take(count.min(MAX_PLANETS)).enumerate() {
        mask |= (owner.to_bits() as u64) << (i * 2);
    }
    mask
}

/// Helper to pack 2-bit per-planet site capture mask into a 48-bit `u64` bitfield.
#[inline]
pub fn pack_site_mask(site_masks: &[u8; MAX_PLANETS], count: usize) -> u64 {
    let mut mask = 0u64;
    for (i, &sm) in site_masks.iter().take(count.min(MAX_PLANETS)).enumerate() {
        mask |= ((sm & 0b11) as u64) << (i * 2);
    }
    mask
}
