//! Headless Galactic Campaign Mode core (PRD 069).
//!
//! Combines procedural `N`-planet 3D star-sector generation (`galaxy`), adventurer campaign
//! progression/economy/combat-modifier rules (`rules`), and zero-crate pure-ASCII `V1`
//! persistence (`save`).

pub mod galaxy;
pub mod hub;
pub mod rules;
pub mod save;

pub use galaxy::{
    GALAXY_VER, Galaxy, LightingMood, MAX_LANES, MAX_PLANETS, MAX_SITES_PER_PLANET,
    MIN_PLANET_GAP_M, MapDensity, PlanetNode, PlanetOwner, PlanetPerk, PlanetTier,
    SECTOR_MAX_RADIUS_M, SectorSize, SectorTopology, SiteNode, SiteRole, generate_galaxy,
};
pub use hub::{
    CampaignHubState, HUB_APPROACH_RANGE_M, HUB_MAX_INSTANCES_BUDGET, HUB_MAX_LIGHTS_BUDGET,
    HUB_SLIPSTREAM_BOOST, HubStepOutcome,
};
pub use rules::{
    BattleOutcome, COST_ELITE_LICENSE, COST_HULL_REPAIR, COST_JET_LICENSE, COST_MK2_MASTERY,
    COST_ORDER_COVERT_SABOTAGE, COST_ORDER_ORBITAL_BARRAGE, COST_ORDER_REINFORCEMENTS,
    COST_SUBSYSTEM_REPAIR, CampaignBattleSetup, CampaignDiff, CampaignEndState, FlagshipStatus,
    FleetOrders, HULL_REPAIR_GAIN, PostBattleReport, SUB_ALL_MASK, SUB_BRIDGE, SUB_ENGINES,
    SUB_SHIELD_GEN, SUB_TURRETS, UNLOCK_ELITE, UNLOCK_JET, apply_campaign_flagship_state,
    build_battle_setup, buy_elite_license, buy_fleet_order, buy_hull_repair, buy_jet_license,
    buy_mk2_mastery, buy_subsystem_repair, compute_ai_tier, compute_passive_supply_cr,
    evaluate_end_state, field_patch_flagship, initial_class_mastery_from_mk2, is_planet_drop_ready,
    is_planet_patrol_ready, pick_ai_raid_target, resolve_battle_outcome,
};
pub use save::{
    CAMPAIGN_SAVE_BUF_SIZE, parse_campaign, serialize_campaign, serialize_campaign_into,
};
#[cfg(not(target_arch = "wasm32"))]
pub use save::{
    load_campaign_from_path, load_native_campaign, native_campaign_path, save_campaign_to_path,
    save_native_campaign,
};

use crate::types::{Faction, WeaponVariant};

/// Direction and payload for a bidirectional `1.3 s` hyperspace warp transition (PRD 069 & PRD 070).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarpKind {
    /// 3D Sector Flight Hub -> Planet surface / orbital battle or friendly patrol.
    ToBattle {
        node_idx: u8,
        site_idx: u8,
        patrol: bool,
    },
    /// Planet high orbit -> 3D Sector Flight Hub outside `from_node`.
    ToHub { from_node: u8, patrol: bool },
}

impl Default for WarpKind {
    fn default() -> Self {
        Self::ToBattle {
            node_idx: 0,
            site_idx: 0,
            patrol: false,
        }
    }
}

/// Hyperspace / warp-dive & reverse orbital breakout state (`1.3 s` duration).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WarpState {
    pub active: bool,
    pub elapsed: f32,
    pub duration: f32,
    pub alpha: f32,
    pub swapped: bool,
    pub kind: WarpKind,
}

impl WarpState {
    /// End of ramp-up phase (`0.00..0.45 s`: FOV `70 -> 106`, `fx_params.z 0 -> 1`, `alpha 0 -> 1`).
    pub const RAMP_END: f32 = 0.45;
    /// End of opaque hold phase (`0.45..0.75 s`: `alpha == 1.0`, executes scene/phase swap).
    pub const HOLD_END: f32 = 0.75;
    /// Total warp duration (`1.30 s`; `0.75..1.30 s` fades `alpha 1 -> 0` + settles FOV & streaks).
    pub const DEFAULT_DURATION: f32 = 1.30;

    #[inline]
    pub fn start_to_battle(&mut self, node_idx: u8, site_idx: u8, patrol: bool) {
        self.active = true;
        self.elapsed = 0.0;
        self.duration = Self::DEFAULT_DURATION;
        self.alpha = 0.0;
        self.swapped = false;
        self.kind = WarpKind::ToBattle {
            node_idx,
            site_idx,
            patrol,
        };
    }

    #[inline]
    pub fn start_to_hub(&mut self, from_node: u8, patrol: bool) {
        self.active = true;
        self.elapsed = 0.0;
        self.duration = Self::DEFAULT_DURATION;
        self.alpha = 0.0;
        self.swapped = false;
        self.kind = WarpKind::ToHub { from_node, patrol };
    }

    #[inline]
    pub fn is_to_hub(&self) -> bool {
        matches!(self.kind, WarpKind::ToHub { .. })
    }

    #[inline]
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Advances the `1.3 s` warp-dive clock and updates `alpha`.
    /// Returns `true` on the exact tick when the opaque hold (`alpha == 1.0`) is reached and
    /// `rebuild_map` + battle setup should execute (`!self.swapped`).
    #[inline]
    pub fn advance(&mut self, dt: f32) -> bool {
        if !self.active {
            self.alpha = 0.0;
            return false;
        }
        let dur = self.duration.max(Self::DEFAULT_DURATION);
        self.elapsed += dt.max(0.0);
        if self.elapsed < Self::RAMP_END {
            let t = (self.elapsed / Self::RAMP_END).clamp(0.0, 1.0);
            self.alpha = t * t * (3.0 - 2.0 * t);
            false
        } else if self.elapsed < Self::HOLD_END {
            self.alpha = 1.0;
            !self.swapped
        } else if self.elapsed < dur {
            let u = ((self.elapsed - Self::HOLD_END) / (dur - Self::HOLD_END)).clamp(0.0, 1.0);
            self.alpha = 1.0 - (u * u * (3.0 - 2.0 * u));
            !self.swapped
        } else {
            self.reset();
            false
        }
    }

    /// Dynamic warp-dive camera FOV (`70° -> 106°` during ramp, `106°` hold, `106° -> base_fov` fade).
    #[inline]
    pub fn fov_deg(&self, base_fov: f32) -> f32 {
        if !self.active {
            return base_fov;
        }
        let dur = self.duration.max(Self::DEFAULT_DURATION);
        if self.elapsed < Self::RAMP_END {
            let t = (self.elapsed / Self::RAMP_END).clamp(0.0, 1.0);
            let ease = t * t;
            70.0 + (106.0 - 70.0) * ease
        } else if self.elapsed < Self::HOLD_END {
            106.0
        } else {
            let u = ((self.elapsed - Self::HOLD_END) / (dur - Self::HOLD_END)).clamp(0.0, 1.0);
            let ease = u * u * (3.0 - 2.0 * u);
            106.0 + (base_fov - 106.0) * ease
        }
    }

    /// Hyperspace streak intensity (`fx_params.z`: `0 -> 1.0` ramp, `1.0` hold, `1.0 -> 0` fade).
    #[inline]
    pub fn speed_factor(&self) -> f32 {
        if !self.active {
            return 0.0;
        }
        let dur = self.duration.max(Self::DEFAULT_DURATION);
        if self.elapsed < Self::RAMP_END {
            (self.elapsed / Self::RAMP_END).clamp(0.0, 1.0)
        } else if self.elapsed < Self::HOLD_END {
            1.0
        } else {
            let u = ((self.elapsed - Self::HOLD_END) / (dur - Self::HOLD_END)).clamp(0.0, 1.0);
            1.0 - u
        }
    }

    /// Orbital descent heat pulse (`fx_params.x`: `0.6 -> 0.0` during post-swap descent into battle).
    #[inline]
    pub fn reentry_intensity(&self) -> f32 {
        if !self.active || self.is_to_hub() || self.elapsed < Self::RAMP_END {
            return 0.0;
        }
        let dur = self.duration.max(Self::DEFAULT_DURATION);
        if self.elapsed < Self::HOLD_END {
            0.6
        } else {
            let u = ((self.elapsed - Self::HOLD_END) / (dur - Self::HOLD_END)).clamp(0.0, 1.0);
            0.6 * (1.0 - u)
        }
    }
}

/// Complete single-player Galactic Campaign run state hosted inside `Simulation`.
#[derive(Debug, Clone)]
pub struct CampaignState {
    pub active: bool,
    /// Defaults `false` in `Simulation::new*` so `cargo test` never reads/writes `$HOME`.
    pub persist_enabled: bool,
    pub dirty: bool,
    pub galaxy: Galaxy,
    pub diff: CampaignDiff,
    pub player_faction: Faction,
    pub turn: u32,
    pub credits: u32,
    pub ai_tier: u8,
    pub ai_cooldown: u8,
    pub player_node: u8,
    pub enemy_node: u8,
    pub defense_node: Option<u8>,
    pub defense_immune_node: Option<u8>,
    pub ai_target_node: Option<u8>,
    pub owners: [PlanetOwner; MAX_PLANETS],
    pub site_masks: [u8; MAX_PLANETS],
    pub fortified_mask: u32,
    pub player_flagship: FlagshipStatus,
    pub enemy_flagship: FlagshipStatus,
    pub unlock_mask: u8,
    pub mk2_mask: u8,
    pub weapon_variants: [WeaponVariant; 6],
    pub pending_orders: FleetOrders,
    pub warp: WarpState,
    pub end_state: CampaignEndState,
    pub last_report: Option<PostBattleReport>,
    pub active_battle: Option<(u8, u8)>,
}

impl Default for CampaignState {
    fn default() -> Self {
        Self {
            active: false,
            persist_enabled: false,
            dirty: false,
            galaxy: Galaxy::default(),
            diff: CampaignDiff::Standard,
            player_faction: Faction::Vanguard,
            turn: 0,
            credits: SectorSize::Medium.starting_credits(),
            ai_tier: 0,
            ai_cooldown: SectorSize::Medium.ai_raid_cooldown(),
            player_node: 0,
            enemy_node: 0,
            defense_node: None,
            defense_immune_node: None,
            ai_target_node: None,
            owners: [PlanetOwner::Neutral; MAX_PLANETS],
            site_masks: [0; MAX_PLANETS],
            fortified_mask: 0,
            player_flagship: FlagshipStatus::full(),
            enemy_flagship: FlagshipStatus::full(),
            unlock_mask: 0,
            mk2_mask: 0,
            weapon_variants: [WeaponVariant::PrimaryA; 6],
            pending_orders: FleetOrders::NONE,
            warp: WarpState::default(),
            end_state: CampaignEndState::Ongoing,
            last_report: None,
            active_battle: None,
        }
    }
}

impl CampaignState {
    /// Starts a fresh Galactic Campaign run for `(seed, size, diff, faction)`.
    #[inline(never)]
    pub fn new_campaign(seed: u64, size: SectorSize, diff: CampaignDiff, faction: Faction) -> Self {
        let player_faction = rules::normalize_player_faction(faction);
        let galaxy = generate_galaxy(seed, size);
        let owners = galaxy.initial_owners();
        let player_node = galaxy.homeworld_for(player_faction);
        let enemy_node = galaxy.homeworld_for(player_faction.enemy());
        let credits = size
            .starting_credits()
            .saturating_add(diff.starting_credit_bonus());

        let mut state = Self {
            active: true,
            persist_enabled: false,
            dirty: true,
            galaxy,
            diff,
            player_faction,
            turn: 0,
            credits,
            ai_tier: 0,
            ai_cooldown: size.ai_raid_cooldown(),
            player_node,
            enemy_node,
            defense_node: None,
            defense_immune_node: None,
            ai_target_node: None,
            owners,
            site_masks: [0; MAX_PLANETS],
            fortified_mask: 0,
            player_flagship: FlagshipStatus::full(),
            enemy_flagship: FlagshipStatus::full(),
            unlock_mask: 0,
            mk2_mask: 0,
            weapon_variants: [WeaponVariant::PrimaryA; 6],
            pending_orders: FleetOrders::NONE,
            warp: WarpState::default(),
            end_state: CampaignEndState::Ongoing,
            last_report: None,
            active_battle: None,
        };
        let player_worlds = state.count_owned(state.player_owner());
        state.ai_tier = compute_ai_tier(
            player_worlds,
            state.galaxy.planet_count as usize,
            diff,
            false,
        );
        state.ai_target_node = pick_ai_raid_target(&state);
        state
    }

    #[inline]
    pub const fn player_owner(&self) -> PlanetOwner {
        PlanetOwner::from_faction(self.player_faction)
    }

    #[inline]
    pub const fn enemy_owner(&self) -> PlanetOwner {
        PlanetOwner::from_faction(self.player_faction.enemy())
    }

    #[inline]
    pub const fn player_homeworld(&self) -> u8 {
        self.galaxy.homeworld_for(self.player_faction)
    }

    #[inline]
    pub const fn enemy_homeworld(&self) -> u8 {
        self.galaxy.homeworld_for(self.player_faction.enemy())
    }

    #[inline]
    pub fn count_owned(&self, owner: PlanetOwner) -> usize {
        let n = (self.galaxy.planet_count as usize).min(MAX_PLANETS);
        self.owners[..n].iter().filter(|&&o| o == owner).count()
    }

    #[inline]
    pub fn player_world_fraction(&self) -> f32 {
        let n = self.galaxy.planet_count.max(1) as f32;
        (self.count_owned(self.player_owner()) as f32) / n
    }

    #[inline]
    pub fn player_has_perk(&self, perk: PlanetPerk) -> bool {
        let n = (self.galaxy.planet_count as usize).min(MAX_PLANETS);
        let player_owner = self.player_owner();
        (0..n).any(|i| self.owners[i] == player_owner && self.galaxy.planets[i].perk == Some(perk))
    }

    #[inline]
    pub fn player_has_perk_at_or_adjacent(&self, perk: PlanetPerk, node_idx: usize) -> bool {
        let n = (self.galaxy.planet_count as usize).min(MAX_PLANETS);
        if node_idx >= n {
            return false;
        }
        let player_owner = self.player_owner();
        let target = &self.galaxy.planets[node_idx];
        (0..n).any(|i| {
            self.owners[i] == player_owner
                && self.galaxy.planets[i].perk == Some(perk)
                && (i == node_idx || target.is_adjacent(i))
        })
    }

    #[inline]
    pub const fn has_jet_license(&self) -> bool {
        (self.unlock_mask & UNLOCK_JET) != 0
    }

    #[inline]
    pub const fn has_elite_license(&self) -> bool {
        (self.unlock_mask & UNLOCK_ELITE) != 0
    }

    #[inline]
    pub const fn has_mk2_mastery(&self, class_slot: usize) -> bool {
        class_slot < 6 && (self.mk2_mask & (1u8 << class_slot)) != 0
    }

    #[inline]
    pub fn is_planet_drop_ready(&self, node_idx: usize) -> bool {
        is_planet_drop_ready(self, node_idx)
    }

    #[inline]
    pub fn is_planet_patrol_ready(&self, node_idx: usize) -> bool {
        is_planet_patrol_ready(self, node_idx)
    }

    /// Returns `true` when `node_idx` can be entered from the Hub/Map (combat drop OR friendly patrol).
    #[inline]
    pub fn is_planet_landable(&self, node_idx: usize) -> bool {
        self.is_planet_drop_ready(node_idx) || self.is_planet_patrol_ready(node_idx)
    }

    /// Returns `true` when attacking Site 2 of a 2-site planet whose Site 1 is already captured.
    #[inline]
    pub fn is_operational_momentum(&self, planet_idx: usize, site_idx: usize) -> bool {
        let n = (self.galaxy.planet_count as usize).min(MAX_PLANETS);
        if planet_idx >= n || site_idx != 1 {
            return false;
        }
        self.galaxy.planets[planet_idx].site_count >= 2 && (self.site_masks[planet_idx] & 0b01) != 0
    }

    /// Returns the nearest friendly world to `from_idx` (by BFS hops, breaking ties by 3D distance),
    /// falling back to `player_homeworld()` if none exist.
    #[inline(never)]
    pub fn nearest_friendly_node(&self, from_idx: u8) -> u8 {
        let n = (self.galaxy.planet_count as usize).min(MAX_PLANETS);
        if n == 0 {
            return 0;
        }
        let from = (from_idx as usize).min(n - 1);
        let from_pos = self.galaxy.planets[from].pos;
        let player_owner = self.player_owner();

        let mut best: Option<(u8, u8, f32)> = None;
        for i in 0..n {
            if self.owners[i] != player_owner {
                continue;
            }
            let hops = self
                .galaxy
                .bfs_distance(from as u8, i as u8)
                .unwrap_or(u8::MAX);
            let dist_sq = self.galaxy.planets[i].pos.distance_squared(from_pos);
            let better = match best {
                None => true,
                Some((_, bh, bd)) => hops < bh || (hops == bh && dist_sq < bd),
            };
            if better {
                best = Some((i as u8, hops, dist_sq));
            }
        }
        best.map_or(self.player_homeworld(), |(idx, _, _)| idx)
    }

    /// Consumes the `dirty` flag once (e.g. for Web/Android/Native save hooks).
    #[inline]
    pub fn take_dirty(&mut self) -> bool {
        let was = self.dirty;
        self.dirty = false;
        was
    }
}

#[cfg(test)]
mod tests;
