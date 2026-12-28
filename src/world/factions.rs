//! Central faction doctrine profiles, `MapSize`-scaled roster configs, cruiser marine slots,
//! and playable-side helpers (PRD 038).

use crate::terrain_math::MapSize;
use crate::types::{Faction, InfantryClass};

/// Maximum active bonus-class (`Jet` / `Infiltrator`) AI troopers allowed per side once escalated.
pub const MAX_BONUS_AI_PER_SIDE: usize = 3;

/// Asymmetric combat & survivability profile for one faction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FactionProfile {
    pub hp_mul: f32,
    pub shield_mul: f32,
    pub shield_regen_delay: f32,
    pub shield_regen_rate: f32,
    pub sprint_mul: f32,
    pub spread_mul: f32,
    pub heat_cool_mul: f32,
    pub damage_mul: f32,
    pub rof_cd_mul: f32,
    pub headshot_bonus: f32,
}

pub const VANGUARD_PROFILE: FactionProfile = FactionProfile {
    hp_mul: 1.00,
    shield_mul: 1.25,
    shield_regen_delay: 2.6,
    shield_regen_rate: 16.0,
    sprint_mul: 1.00,
    spread_mul: 0.88,
    heat_cool_mul: 1.12,
    damage_mul: 1.00,
    rof_cd_mul: 1.00,
    headshot_bonus: 0.05,
};

pub const DOMINION_PROFILE: FactionProfile = FactionProfile {
    hp_mul: 1.15,
    shield_mul: 0.75,
    shield_regen_delay: 3.6,
    shield_regen_rate: 11.0,
    sprint_mul: 1.05,
    spread_mul: 1.08,
    heat_cool_mul: 0.94,
    damage_mul: 1.08,
    rof_cd_mul: 0.93,
    headshot_bonus: 0.0,
};

pub const NEUTRAL_PROFILE: FactionProfile = FactionProfile {
    hp_mul: 1.00,
    shield_mul: 1.00,
    shield_regen_delay: 3.2,
    shield_regen_rate: 12.0,
    sprint_mul: 1.00,
    spread_mul: 1.00,
    heat_cool_mul: 1.00,
    damage_mul: 1.00,
    rof_cd_mul: 1.00,
    headshot_bonus: 0.0,
};

impl FactionProfile {
    #[inline]
    pub const fn for_faction(faction: Faction) -> &'static Self {
        match faction {
            Faction::Vanguard => &VANGUARD_PROFILE,
            Faction::Dominion => &DOMINION_PROFILE,
            Faction::Neutral => &NEUTRAL_PROFILE,
        }
    }
}

/// Deterministic `MapSize`-scaled battlefield team counts and ticket pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RosterConfig {
    pub ground_ai_per_side: usize,
    pub cruiser_marines_per_ship: usize,
    pub ai_fighters_per_side: usize,
    pub ai_tanks_per_side: usize,
    pub parked_tanks_per_side: usize,
    pub starting_tickets: i32,
}

impl RosterConfig {
    #[inline]
    pub const fn hover_tanks_per_side(self) -> usize {
        self.ai_tanks_per_side + self.parked_tanks_per_side
    }
}

/// Returns the scaled roster and starting ticket count for `(size, is_indoor)`.
#[inline]
pub const fn roster_for_size(size: MapSize, is_indoor: bool) -> RosterConfig {
    let (ground_ai, marines, fighters, ai_tanks, parked_tanks, tickets) = match size {
        MapSize::Small => (if is_indoor { 16 } else { 14 }, 3, 6, 1, 1, 150),
        MapSize::Medium => (if is_indoor { 20 } else { 18 }, 5, 8, 2, 1, 200),
        MapSize::Large => (if is_indoor { 24 } else { 22 }, 6, 10, 2, 2, 260),
    };
    RosterConfig {
        ground_ai_per_side: ground_ai,
        cruiser_marines_per_ship: marines,
        ai_fighters_per_side: fighters,
        ai_tanks_per_side: if is_indoor { 0 } else { ai_tanks },
        parked_tanks_per_side: if is_indoor { 0 } else { parked_tanks },
        starting_tickets: tickets,
    }
}

/// Doctrine-weighted AI infantry class selection for initial ground squad spawns.
#[inline]
pub const fn ai_class_for_slot(faction: Faction, slot: usize) -> InfantryClass {
    const VANGUARD_MIX: [InfantryClass; 10] = [
        InfantryClass::Trooper,
        InfantryClass::Marksman,
        InfantryClass::Engineer,
        InfantryClass::Heavy,
        InfantryClass::Trooper,
        InfantryClass::Marksman,
        InfantryClass::Engineer,
        InfantryClass::Heavy,
        InfantryClass::Marksman,
        InfantryClass::Trooper,
    ];
    const DOMINION_MIX: [InfantryClass; 10] = [
        InfantryClass::Trooper,
        InfantryClass::Heavy,
        InfantryClass::Trooper,
        InfantryClass::Trooper,
        InfantryClass::Heavy,
        InfantryClass::Marksman,
        InfantryClass::Trooper,
        InfantryClass::Heavy,
        InfantryClass::Trooper,
        InfantryClass::Engineer,
    ];
    const NEUTRAL_MIX: [InfantryClass; 5] = [
        InfantryClass::Trooper,
        InfantryClass::Trooper,
        InfantryClass::Heavy,
        InfantryClass::Marksman,
        InfantryClass::Engineer,
    ];
    match faction {
        Faction::Vanguard => VANGUARD_MIX[slot % VANGUARD_MIX.len()],
        Faction::Dominion => DOMINION_MIX[slot % DOMINION_MIX.len()],
        Faction::Neutral => NEUTRAL_MIX[slot % NEUTRAL_MIX.len()],
    }
}

/// Six validated walkable interior patrol slots & classes inside each Capital Cruiser.
/// Every endpoint sits clear of `CRUISER_INTERIOR_WALLS`, `CRUISER_INTERIOR_COVER`,
/// and `CRUISER_CORE_COLLIDERS`.
pub const MARINE_SLOTS: [([f32; 3], InfantryClass); 6] = [
    // 0: Hangar Fore doorway guard
    ([0.0, -15.5, -12.0], InfantryClass::Trooper),
    // 1: Fore Spine corridor guard
    ([0.0, -15.5, -55.0], InfantryClass::Heavy),
    // 2: Aft Reactor bay front guard
    ([0.0, -15.5, 93.0], InfantryClass::Trooper),
    // 3: Hangar Aft doorway guard
    ([0.0, -15.5, 58.0], InfantryClass::Engineer),
    // 4: Fore Port Shield Generator chamber guard
    ([-16.0, -15.5, -55.0], InfantryClass::Marksman),
    // 5: Forward Command Vault (Bridge) guard
    ([0.0, -15.5, -85.0], InfantryClass::Heavy),
];

/// Paired patrol endpoints corresponding to each index in `MARINE_SLOTS`.
pub const MARINE_PATROL_PAIRS: [([f32; 3], [f32; 3]); 6] = [
    ([-12.0, -15.5, -12.0], [12.0, -15.5, -12.0]),
    ([0.0, -15.5, -40.0], [0.0, -15.5, -72.0]),
    ([-9.0, -15.5, 93.0], [9.0, -15.5, 93.0]),
    ([-10.0, -15.5, 58.0], [10.0, -15.5, 58.0]),
    ([-16.0, -15.5, -46.0], [-16.0, -15.5, -64.0]),
    ([-12.0, -15.5, -85.0], [12.0, -15.5, -85.0]),
];

/// Sanitizes an optional player faction to a playable side (`Vanguard` or `Dominion`).
#[inline]
pub const fn sanitize_playable(faction: Option<Faction>) -> Faction {
    match faction {
        Some(Faction::Dominion) => Faction::Dominion,
        _ => Faction::Vanguard,
    }
}

/// Flips between the two playable factions (`Vanguard <-> Dominion`).
#[inline]
pub const fn toggle_playable(faction: Faction) -> Faction {
    match faction {
        Faction::Dominion => Faction::Vanguard,
        _ => Faction::Dominion,
    }
}

/// Capital Cruiser array index owning the faction's orbital hangar (`0` = Vanguard, `1` = Dominion).
#[inline]
pub const fn flagship_index(faction: Faction) -> usize {
    match faction {
        Faction::Dominion => 1,
        _ => 0,
    }
}

/// Uppercase ASCII flagship display name for `faction`.
#[inline]
pub const fn flagship_name(faction: Faction) -> &'static str {
    match faction {
        Faction::Dominion => "IDS SOVEREIGN",
        _ => "VCS RESOLUTE",
    }
}

/// Uppercase ASCII full coalition name for `faction`.
#[inline]
pub const fn faction_full_name(faction: Faction) -> &'static str {
    match faction {
        Faction::Dominion => "IRON DOMINION",
        _ => "VANGUARD COALITION",
    }
}

/// Parses `--faction <vanguard|dominion>` (case-insensitive with short aliases).
#[inline(never)]
pub fn parse_faction_cli(raw: &str) -> Option<Faction> {
    if raw.eq_ignore_ascii_case("vanguard")
        || raw.eq_ignore_ascii_case("van")
        || raw.eq_ignore_ascii_case("v")
    {
        Some(Faction::Vanguard)
    } else if raw.eq_ignore_ascii_case("dominion")
        || raw.eq_ignore_ascii_case("dom")
        || raw.eq_ignore_ascii_case("d")
    {
        Some(Faction::Dominion)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec3;
    use crate::observability::Config;
    use crate::physics::world_colliders::{
        CRUISER_CORE_COLLIDERS, CRUISER_INTERIOR_COVER, CRUISER_INTERIOR_WALLS,
    };
    use crate::terrain_math::{BuildingDensity, MapOverrides, MapSpec};
    use crate::world::{CapitalShip, PilotKind, Trooper, World};

    #[test]
    fn faction_profiles_and_trooper_stats_are_asymmetric() {
        let van = FactionProfile::for_faction(Faction::Vanguard);
        let dom = FactionProfile::for_faction(Faction::Dominion);
        let neu = FactionProfile::for_faction(Faction::Neutral);

        assert!(van.shield_mul > dom.shield_mul);
        assert!(van.shield_regen_delay < dom.shield_regen_delay);
        assert!(van.shield_regen_rate > dom.shield_regen_rate);
        assert!(van.spread_mul < dom.spread_mul);
        assert!(van.heat_cool_mul > dom.heat_cool_mul);
        assert!(van.headshot_bonus > dom.headshot_bonus);

        assert!(dom.hp_mul > van.hp_mul);
        assert!(dom.sprint_mul > van.sprint_mul);
        assert!(dom.damage_mul > van.damage_mul);
        assert!(dom.rof_cd_mul < van.rof_cd_mul);

        assert_eq!(neu.hp_mul, 1.0);
        assert_eq!(neu.shield_mul, 1.0);
        assert_eq!(neu.damage_mul, 1.0);
        assert_eq!(neu.spread_mul, 1.0);

        let mut vt = Trooper::new(
            1,
            false,
            Faction::Vanguard,
            InfantryClass::Trooper,
            Vec3::ZERO,
        );
        let mut dt = Trooper::new(
            2,
            false,
            Faction::Dominion,
            InfantryClass::Trooper,
            Vec3::ZERO,
        );
        assert!((vt.max_health - 100.0).abs() < 1e-3);
        assert!((vt.max_shield - 50.0).abs() < 1e-3);
        assert!((dt.max_health - 115.0).abs() < 1e-3);
        assert!((dt.max_shield - 30.0).abs() < 1e-3);

        vt.apply_class(InfantryClass::Heavy);
        dt.apply_class(InfantryClass::Heavy);
        assert!((vt.max_health - 150.0).abs() < 1e-3);
        assert!((vt.max_shield - 81.25).abs() < 1e-3);
        assert!((dt.max_health - 172.5).abs() < 1e-3);
        assert!((dt.max_shield - 48.75).abs() < 1e-3);

        vt.sprinting = true;
        dt.sprinting = true;
        assert!(
            dt.move_speed() > vt.move_speed(),
            "Dominion sprint must exceed Vanguard sprint"
        );

        let _ = vt.take_damage_with_effects(1.0, 1.0, false, 0.0);
        let _ = dt.take_damage_with_effects(1.0, 1.0, false, 0.0);
        assert!(
            vt.shield_regen_delay < dt.shield_regen_delay,
            "Vanguard shield regen delay must be shorter than Dominion"
        );

        // AI class composition skew: Vanguard favors Marksman+Engineer; Dominion favors Trooper+Heavy
        let van_support = (0..20)
            .filter(|&i| {
                matches!(
                    ai_class_for_slot(Faction::Vanguard, i),
                    InfantryClass::Marksman | InfantryClass::Engineer
                )
            })
            .count();
        let dom_assault = (0..20)
            .filter(|&i| {
                matches!(
                    ai_class_for_slot(Faction::Dominion, i),
                    InfantryClass::Trooper | InfantryClass::Heavy
                )
            })
            .count();
        assert!(van_support > 6, "van_support={van_support}");
        assert!(dom_assault >= 14, "dom_assault={dom_assault}");
    }

    #[test]
    fn roster_scales_across_all_map_sizes_without_overlaps_or_nans() {
        let expected = [
            (MapSize::Small, false, 14, 3, 6, 1, 1, 150),
            (MapSize::Small, true, 16, 3, 6, 0, 0, 150),
            (MapSize::Medium, false, 18, 5, 8, 2, 1, 200),
            (MapSize::Medium, true, 20, 5, 8, 0, 0, 200),
            (MapSize::Large, false, 22, 6, 10, 2, 2, 260),
            (MapSize::Large, true, 24, 6, 10, 0, 0, 260),
        ];
        for &(size, indoor, gai, mar, ftr, ait, pkt, tkt) in &expected {
            let r = roster_for_size(size, indoor);
            assert_eq!(r.ground_ai_per_side, gai);
            assert_eq!(r.cruiser_marines_per_ship, mar);
            assert_eq!(r.ai_fighters_per_side, ftr);
            assert_eq!(r.ai_tanks_per_side, ait);
            assert_eq!(r.parked_tanks_per_side, pkt);
            assert_eq!(r.starting_tickets, tkt);

            let ovr = MapOverrides {
                map_size: Some(size),
                building_density: Some(if indoor {
                    BuildingDensity::Indoor
                } else {
                    BuildingDensity::Mixed
                }),
                ..MapOverrides::default()
            };
            let world = World::from_map(MapSpec::generate(42, ovr));
            assert_eq!(world.troopers.len(), 1 + gai * 2 + mar * 2);
            assert_eq!(world.hover_tanks.len(), (ait + pkt) * 2);
            let ai_fighters = world
                .starfighters
                .iter()
                .filter(|f| f.pilot == PilotKind::Ai)
                .count();
            assert_eq!(ai_fighters, ftr * 2);

            for t in &world.troopers {
                assert!(
                    t.position.x.is_finite()
                        && t.position.y.is_finite()
                        && t.position.z.is_finite()
                );
            }
            for (i, a) in world.hover_tanks.iter().enumerate() {
                assert!(
                    a.position.x.is_finite()
                        && a.position.y.is_finite()
                        && a.position.z.is_finite()
                );
                for b in world.hover_tanks.iter().skip(i + 1) {
                    assert!(
                        a.position.distance(b.position) >= 8.0,
                        "size {size:?}: tanks overlap at {:?} vs {:?}",
                        a.position,
                        b.position
                    );
                }
            }
        }
    }

    #[test]
    fn all_six_cruiser_marine_slots_and_patrols_are_walkable_and_unobstructed() {
        let ship = CapitalShip::new(
            0,
            "VCS RESOLUTE",
            Faction::Vanguard,
            Vec3::new(0.0, 3600.0, 0.0),
            Vec3::new(0.0, 3600.0, 1000.0),
        );
        let pad = 0.65f32;
        let overlaps_box = |p: Vec3, boxes: &[([f32; 3], [f32; 3])]| -> bool {
            boxes.iter().any(|&(mn, mx)| {
                p.x >= mn[0] - pad
                    && p.x <= mx[0] + pad
                    && p.z >= mn[2] - pad
                    && p.z <= mx[2] + pad
                    && p.y + 1.8 > mn[1]
                    && p.y < mx[1]
            })
        };
        for (i, &(slot, _)) in MARINE_SLOTS.iter().enumerate() {
            let (pa, pb) = MARINE_PATROL_PAIRS[i];
            for sample in [slot, pa, pb] {
                let p = Vec3::from_array(sample);
                let wp = ship.local_to_world(p);
                assert!(
                    ship.is_in_interior(wp),
                    "marine slot {i} point {p:?} outside cruiser interior"
                );
                assert!(
                    !overlaps_box(p, &CRUISER_INTERIOR_WALLS),
                    "marine slot {i} point {p:?} overlaps CRUISER_INTERIOR_WALLS"
                );
                assert!(
                    !overlaps_box(p, &CRUISER_INTERIOR_COVER),
                    "marine slot {i} point {p:?} overlaps CRUISER_INTERIOR_COVER"
                );
                assert!(
                    !overlaps_box(p, &CRUISER_CORE_COLLIDERS),
                    "marine slot {i} point {p:?} overlaps CRUISER_CORE_COLLIDERS"
                );
            }
        }
    }

    #[test]
    fn cli_faction_flag_parses_and_validates() {
        let dom = Config::from_args(["--faction", "dominion"]).expect("valid dominion");
        assert_eq!(dom.map_overrides.player_faction, Some(Faction::Dominion));
        let van = Config::from_args(["--faction", "VAN"]).expect("valid vanguard");
        assert_eq!(van.map_overrides.player_faction, Some(Faction::Vanguard));
        assert!(Config::from_args(["--faction", "neutral"]).is_err());
        assert!(Config::usage().contains("--faction"));
    }

    #[test]
    fn flagship_and_label_helpers_are_pure_uppercase_ascii() {
        for fac in [Faction::Vanguard, Faction::Dominion] {
            for s in [flagship_name(fac), faction_full_name(fac)] {
                assert!(s.bytes().all(|b| (32..=95).contains(&b)));
            }
        }
        assert_eq!(toggle_playable(Faction::Vanguard), Faction::Dominion);
        assert_eq!(toggle_playable(Faction::Dominion), Faction::Vanguard);
        assert_eq!(sanitize_playable(Some(Faction::Neutral)), Faction::Vanguard);
        assert_eq!(flagship_index(Faction::Vanguard), 0);
        assert_eq!(flagship_index(Faction::Dominion), 1);
    }
}
