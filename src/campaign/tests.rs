use super::CampaignState;
use super::galaxy::{
    GALAXY_VER, MAX_PLANETS, MIN_PLANET_GAP_M, PlanetOwner, PlanetPerk, PlanetTier,
    SECTOR_MAX_RADIUS_M, SectorSize, SectorTopology, SiteRole, generate_galaxy,
    pick_unique_planet_name,
};
use super::rules::{
    BattleOutcome, COST_ELITE_LICENSE, COST_HULL_REPAIR, COST_JET_LICENSE, COST_MK2_MASTERY,
    COST_ORDER_COVERT_SABOTAGE, COST_ORDER_ORBITAL_BARRAGE, COST_ORDER_REINFORCEMENTS,
    COST_SUBSYSTEM_REPAIR, CampaignDiff, CampaignEndState, FlagshipStatus, FleetOrders, SUB_BRIDGE,
    SUB_ENGINES, SUB_SHIELD_GEN, SUB_TURRETS, apply_campaign_flagship_state, build_battle_setup,
    buy_elite_license, buy_fleet_order, buy_hull_repair, buy_jet_license, buy_mk2_mastery,
    buy_subsystem_repair, compute_ai_tier, evaluate_end_state, field_patch_flagship,
    initial_class_mastery_from_mk2, is_planet_drop_ready, resolve_battle_outcome,
};
use super::save::{
    CAMPAIGN_SAVE_BUF_SIZE, parse_campaign, serialize_campaign, serialize_campaign_into,
};
use crate::math::Vec3;
use crate::sim::Simulation;
use crate::terrain_math::{BiomeId, BuildingDensity, MapOverrides, MapSize, OwnershipRegime};
use crate::types::{Faction, GamePhase, WeaponVariant};
use crate::world::CapitalShip;

fn is_pure_upper_ascii(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| (32..=95).contains(&b))
}

#[test]
fn galaxy_invariants_across_100_seeds_and_all_sizes() {
    let mut seen_topologies = [false; 4];

    for size in SectorSize::ALL {
        let (min_n, max_n) = size.planet_range();
        let min_hops = size.min_homeworld_hops();

        for seed_idx in 0..100u64 {
            let seed = 0x1000_0001u64
                .wrapping_add(seed_idx.wrapping_mul(0x9E37_79B9_7F4A_7C15))
                .wrapping_add((size as u64) * 17);
            let g = generate_galaxy(seed, size);
            let g2 = generate_galaxy(seed, size);

            // Determinism check
            assert_eq!(g.planet_count, g2.planet_count);
            assert_eq!(g.lane_count, g2.lane_count);
            assert_eq!(g.topology, g2.topology);
            assert_eq!(g.vanguard_home, g2.vanguard_home);
            assert_eq!(g.dominion_home, g2.dominion_home);

            seen_topologies[g.topology as usize] = true;

            let n = g.planet_count as usize;
            assert!(
                (min_n..=max_n).contains(&n),
                "size={size:?} seed={seed:#x} n={n} outside {min_n}..={max_n}"
            );
            assert!(n <= MAX_PLANETS);
            assert_ne!(g.vanguard_home, g.dominion_home);

            // Spatial bounds (r <= 3,200 m) and pairwise spacing (>= 720 m)
            for i in 0..n {
                let p = &g.planets[i];
                let r = p.pos.length();
                assert!(
                    r <= SECTOR_MAX_RADIUS_M + 0.01,
                    "planet {i} r={r} exceeds {SECTOR_MAX_RADIUS_M}"
                );
                assert!(
                    (95.0..=210.0).contains(&p.radius_m),
                    "radius_m={} out of range",
                    p.radius_m
                );
                assert!((-0.381..=0.381).contains(&p.axial_tilt_rad));
                assert!(p.asteroid_belt_count <= 18);
                for c in p.tint_jitter {
                    assert!((0.879..=1.121).contains(&c));
                }
                for (j, other) in g.planets.iter().enumerate().take(n).skip(i + 1) {
                    let gap = p.pos.distance(other.pos);
                    assert!(
                        gap >= MIN_PLANET_GAP_M - 0.01,
                        "size={size:?} seed={seed:#x} gap({i},{j})={gap} < {MIN_PLANET_GAP_M}"
                    );
                }
            }

            // Graph connectivity, degree <= 4, lane symmetry, and Prim MST + flanks count
            let mut lane_adj = [0u32; MAX_PLANETS];
            for &(a, b) in g.lanes_slice() {
                assert!(a < b && (b as usize) < n);
                assert_eq!(lane_adj[a as usize] & (1u32 << b), 0, "duplicate lane");
                lane_adj[a as usize] |= 1u32 << b;
                lane_adj[b as usize] |= 1u32 << a;
            }
            for (i, &expected_adj) in lane_adj.iter().enumerate().take(n) {
                assert_eq!(g.planets[i].adj_mask, expected_adj);
                let deg = g.planets[i].degree();
                assert!(
                    (1..=4).contains(&deg),
                    "planet {i} degree={deg} outside 1..=4"
                );
                assert!(
                    g.bfs_distance(g.vanguard_home, i as u8).is_some(),
                    "planet {i} disconnected from vanguard homeworld"
                );
            }
            assert!((g.lane_count as usize) >= n - 1);

            // BFS Homeworld hop guard
            let hops = g
                .bfs_distance(g.vanguard_home, g.dominion_home)
                .expect("homeworlds must be connected");
            assert!(
                hops >= min_hops,
                "size={size:?} seed={seed:#x} hops={hops} < {min_hops}"
            );

            // Tier counts, Core >= 1 (S >= 8), Homeworld site rules, Indoor <= 25%, Outdoor 15..=25%
            let mut home_count = 0usize;
            let mut core_count = 0usize;
            let mut total_sites = 0usize;
            let mut indoor_sites = 0usize;
            let mut outdoor_sites = 0usize;
            let mut mixed_sites = 0usize;

            for p in g.planets.iter().take(n) {
                match p.tier {
                    PlanetTier::Homeworld => {
                        home_count += 1;
                        assert_eq!(p.site_count, 2);
                        assert!((185.0..=210.0).contains(&p.radius_m));
                        assert_eq!(p.sites[0].role, SiteRole::CitadelIndoor);
                        assert_eq!(p.sites[0].density, BuildingDensity::Indoor);
                        assert_eq!(p.sites[0].map_size, MapSize::Medium);
                        assert!(!p.sites[0].city_skyline);
                        assert_eq!(p.sites[1].role, SiteRole::CityMixed);
                        assert_eq!(p.sites[1].density, BuildingDensity::Mixed);
                        assert_eq!(p.sites[1].map_size, MapSize::Large);
                        assert!(p.sites[1].city_skyline);
                    }
                    PlanetTier::Core => {
                        core_count += 1;
                        assert_eq!(p.site_count, 2);
                    }
                    PlanetTier::Frontier => {
                        assert_eq!(p.site_count, 1);
                        assert!((95.0..=135.0).contains(&p.radius_m));
                    }
                }
                for s in p.sites_slice() {
                    total_sites += 1;
                    match s.role {
                        SiteRole::CitadelIndoor => {
                            indoor_sites += 1;
                            assert!(!s.city_skyline);
                        }
                        SiteRole::FrontierOutdoor => {
                            outdoor_sites += 1;
                            assert!(!s.city_skyline);
                        }
                        SiteRole::CityMixed => {
                            mixed_sites += 1;
                            assert!(s.city_skyline);
                        }
                    }
                }
            }
            let expected_core = ((n as f32 * 0.25).round() as usize).clamp(1, 5);
            assert_eq!(home_count, 2);
            assert_eq!(core_count, expected_core);
            assert!(total_sites >= 8, "total_sites={total_sites} must be >= 8");
            assert!(
                indoor_sites >= 2 && indoor_sites <= total_sites / 4,
                "indoor_sites={indoor_sites} exceeds 25% of {total_sites}"
            );
            let min_out = (total_sites * 15).div_ceil(100);
            let max_out = (total_sites * 25) / 100;
            assert!(
                (min_out..=max_out).contains(&outdoor_sites),
                "outdoor_sites={outdoor_sites} outside {min_out}..={max_out} for S={total_sites}"
            );
            assert_eq!(indoor_sites + outdoor_sites + mixed_sites, total_sites);

            // Round-robin Biome deck deal: first 5 planets cover all 5 BiomeIds!
            let mut biome_mask = 0u8;
            for p in g.planets_slice().iter().take(BiomeId::ALL.len()) {
                biome_mask |= 1u8 << (p.biome as u8);
            }
            assert_eq!(
                biome_mask, 0b1_1111,
                "first 5 planets must deal all 5 biomes"
            );

            // Perk guarantees per SectorSize
            let mut perk_counts = [0usize; 5];
            for p in g.planets_slice() {
                if let Some(pk) = p.perk {
                    perk_counts[pk as usize] += 1;
                }
            }
            match size {
                SectorSize::Small => {
                    assert!(perk_counts[PlanetPerk::Shipyard as usize] >= 1);
                    assert!(perk_counts[PlanetPerk::Munitions as usize] >= 1);
                    let total_perks: usize = perk_counts.iter().sum();
                    assert!(total_perks >= 3);
                }
                SectorSize::Medium => {
                    for pk in PlanetPerk::ALL {
                        assert!(
                            perk_counts[pk as usize] >= 1,
                            "Medium missing perk {pk:?} on seed {seed:#x}"
                        );
                    }
                }
                SectorSize::Large => {
                    assert!(perk_counts[PlanetPerk::Shipyard as usize] >= 2);
                    for pk in PlanetPerk::ALL {
                        assert!(
                            perk_counts[pk as usize] >= 1,
                            "Large missing perk {pk:?} on seed {seed:#x}"
                        );
                    }
                    // Verify at least 1 Shipyard in each sector half (when both halves have internal nodes)
                    let van_pos = g.planets[g.vanguard_home as usize].pos;
                    let dom_pos = g.planets[g.dominion_home as usize].pos;
                    let has_van_internal = g.planets_slice().iter().any(|p| {
                        p.tier != PlanetTier::Homeworld
                            && p.pos.distance_squared(van_pos) <= p.pos.distance_squared(dom_pos)
                    });
                    let has_dom_internal = g.planets_slice().iter().any(|p| {
                        p.tier != PlanetTier::Homeworld
                            && p.pos.distance_squared(dom_pos) < p.pos.distance_squared(van_pos)
                    });
                    if has_van_internal && has_dom_internal {
                        let van_sy = g.planets_slice().iter().any(|p| {
                            p.perk == Some(PlanetPerk::Shipyard)
                                && p.pos.distance_squared(van_pos)
                                    <= p.pos.distance_squared(dom_pos)
                        });
                        let dom_sy = g.planets_slice().iter().any(|p| {
                            p.perk == Some(PlanetPerk::Shipyard)
                                && p.pos.distance_squared(dom_pos) < p.pos.distance_squared(van_pos)
                        });
                        assert!(
                            van_sy && dom_sy,
                            "Large sector must place 1 Shipyard per half"
                        );
                    }
                }
            }

            // Duplicate-free planet & site names, pure uppercase ASCII 32..=95
            for i in 0..n {
                let name = g.planets[i].name();
                assert!(is_pure_upper_ascii(name), "bad planet name: {name}");
                for other in g.planets.iter().take(n).skip(i + 1) {
                    assert_ne!(name, other.name(), "duplicate planet name: {name}");
                }
            }
            let mut all_sites: Vec<&str> = Vec::with_capacity(total_sites);
            for p in g.planets_slice() {
                for s in p.sites_slice() {
                    let sname = s.name();
                    assert!(is_pure_upper_ascii(sname), "bad site name: {sname}");
                    assert!(!all_sites.contains(&sname), "duplicate site name: {sname}");
                    all_sites.push(sname);
                }
            }

            // Starting ownership: 3-state Neutral / Vanguard / Dominion
            let owners = g.initial_owners();
            assert_eq!(owners[g.vanguard_home as usize], PlanetOwner::Vanguard);
            assert_eq!(owners[g.dominion_home as usize], PlanetOwner::Dominion);
            let van_n = owners[..n]
                .iter()
                .filter(|&&o| o == PlanetOwner::Vanguard)
                .count();
            let dom_n = owners[..n]
                .iter()
                .filter(|&&o| o == PlanetOwner::Dominion)
                .count();
            let neu_n = owners[..n]
                .iter()
                .filter(|&&o| o == PlanetOwner::Neutral)
                .count();
            let expected_side = 1 + (n / 6).clamp(1, 2);
            assert_eq!(van_n, expected_side);
            assert_eq!(dom_n, expected_side);
            assert!(neu_n >= 1, "must leave >= 1 Neutral middle world");
        }
    }

    for (idx, seen) in seen_topologies.iter().enumerate() {
        assert!(
            *seen,
            "topology {:?} never appeared across 300 seeds",
            SectorTopology::ALL[idx]
        );
    }
}

#[test]
fn planet_name_collision_probe_and_ascii_labels() {
    let mut planets = [super::galaxy::PlanetNode::default(); MAX_PLANETS];
    let (b0, l0) = pick_unique_planet_name(&planets, 0, 0, 0);
    planets[0].name_buf = b0;
    planets[0].name_len = l0;

    // Requesting the exact same (0, 0) slot must deterministically probe to a unique name
    let (b1, l1) = pick_unique_planet_name(&planets, 1, 0, 0);
    planets[1].name_buf = b1;
    planets[1].name_len = l1;
    assert_ne!(planets[0].name(), planets[1].name());
    assert!(is_pure_upper_ascii(planets[0].name()));
    assert!(is_pure_upper_ascii(planets[1].name()));

    // Verify all enum labels are pure uppercase ASCII 32..=95
    for s in SectorSize::ALL {
        assert!(is_pure_upper_ascii(s.label()));
    }
    for t in SectorTopology::ALL {
        assert!(is_pure_upper_ascii(t.label()));
    }
    for p in PlanetPerk::ALL {
        assert!(is_pure_upper_ascii(p.label()));
        assert!(is_pure_upper_ascii(p.short_label()));
    }
    for d in CampaignDiff::ALL {
        assert!(is_pure_upper_ascii(d.label()));
    }
}

#[test]
fn dispatch_labels_cover_all_six_pure_ascii_states() {
    let mut p = super::galaxy::PlanetNode {
        tier: PlanetTier::Frontier,
        ..Default::default()
    };
    p.sites[0].role = SiteRole::FrontierOutdoor;

    let l_distress = p.dispatch_label(PlanetOwner::Vanguard, true, Faction::Vanguard);
    let l_friendly = p.dispatch_label(PlanetOwner::Vanguard, false, Faction::Vanguard);
    let l_unclaimed = p.dispatch_label(PlanetOwner::Neutral, false, Faction::Vanguard);
    let l_blockade = p.dispatch_label(PlanetOwner::Dominion, false, Faction::Vanguard);

    p.tier = PlanetTier::Core;
    let l_skyline = p.dispatch_label(PlanetOwner::Dominion, false, Faction::Vanguard);

    p.tier = PlanetTier::Homeworld;
    let l_citadel = p.dispatch_label(PlanetOwner::Dominion, false, Faction::Vanguard);

    assert_eq!(l_distress, "DISTRESS RAID");
    assert_eq!(l_friendly, "FRIENDLY PORT");
    assert_eq!(l_unclaimed, "UNCLAIMED FRONTIER");
    assert_eq!(l_blockade, "ORBITAL BLOCKADE");
    assert_eq!(l_skyline, "SKYLINE SIEGE");
    assert_eq!(l_citadel, "CITADEL ASSAULT");

    for lbl in [
        l_distress,
        l_friendly,
        l_unclaimed,
        l_blockade,
        l_skyline,
        l_citadel,
    ] {
        assert!(is_pure_upper_ascii(lbl));
    }
}

#[test]
fn adventurer_drop_readiness_and_enemy_homeworld_unlock() {
    let mut state = CampaignState::new_campaign(
        0xCAFE_1234,
        SectorSize::Large,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let n = state.galaxy.planet_count as usize;
    let van_h = state.player_homeworld() as usize;
    let dom_h = state.enemy_homeworld() as usize;

    // Friendly Homeworld is not drop-ready without a defense flashpoint
    assert!(!is_planet_drop_ready(&state, van_h));
    // Active defense flashpoint immediately makes friendly world drop-ready
    state.defense_node = Some(van_h as u8);
    assert!(is_planet_drop_ready(&state, van_h));
    state.defense_node = None;

    // Every Neutral world is drop-ready immediately
    for i in 0..n {
        if state.owners[i] == PlanetOwner::Neutral {
            assert!(is_planet_drop_ready(&state, i));
        }
    }

    // Enemy Homeworld starts locked (hops >= 5 and < 50% friendly)
    assert!(!is_planet_drop_ready(&state, dom_h));

    // Unlock via adjacent friendly world
    let adj_to_dom = (0..n)
        .find(|&i| state.galaxy.planets[dom_h].is_adjacent(i))
        .expect("enemy homeworld must have adjacent node");
    let prev_owner = state.owners[adj_to_dom];
    state.owners[adj_to_dom] = PlanetOwner::Vanguard;
    assert!(is_planet_drop_ready(&state, dom_h));

    // Restore adjacent node, then unlock via >= 50% friendly worlds
    state.owners[adj_to_dom] = prev_owner;
    assert!(!is_planet_drop_ready(&state, dom_h));
    let mut friendly_count = state.count_owned(PlanetOwner::Vanguard);
    for i in 0..n {
        if friendly_count * 2 >= n {
            break;
        }
        if i != dom_h
            && !state.galaxy.planets[dom_h].is_adjacent(i)
            && state.owners[i] != PlanetOwner::Vanguard
        {
            state.owners[i] = PlanetOwner::Vanguard;
            friendly_count += 1;
        }
    }
    assert!(is_planet_drop_ready(&state, dom_h));
}

#[test]
fn flagship_field_patch_floor_priority_and_capital_ship_apply() {
    // 1. All 4 offline + 0% hull -> 50% hull, Engines & Turrets patched first leaving ShieldGen + Bridge
    let mut st = FlagshipStatus {
        hull_frac: 0.0,
        offline_sub_mask: SUB_SHIELD_GEN | SUB_BRIDGE | SUB_ENGINES | SUB_TURRETS,
    };
    field_patch_flagship(&mut st);
    assert!((st.hull_frac - 0.50).abs() < 1e-5);
    assert_eq!(st.offline_sub_mask, SUB_SHIELD_GEN | SUB_BRIDGE);
    assert_eq!(st.offline_sub_mask.count_ones(), 2);

    // 2. ShieldGen + Engines + Turrets -> patches Engines first, keeps ShieldGen + Turrets
    let mut st2 = FlagshipStatus {
        hull_frac: 0.72,
        offline_sub_mask: SUB_SHIELD_GEN | SUB_ENGINES | SUB_TURRETS,
    };
    field_patch_flagship(&mut st2);
    assert!((st2.hull_frac - 0.72).abs() < 1e-5);
    assert_eq!(st2.offline_sub_mask, SUB_SHIELD_GEN | SUB_TURRETS);

    // 3. ShieldGen + Bridge + Engines -> patches Engines first, keeps ShieldGen + Bridge
    let mut st3 = FlagshipStatus {
        hull_frac: 0.30,
        offline_sub_mask: SUB_SHIELD_GEN | SUB_BRIDGE | SUB_ENGINES,
    };
    field_patch_flagship(&mut st3);
    assert!((st3.hull_frac - 0.50).abs() < 1e-5);
    assert_eq!(st3.offline_sub_mask, SUB_SHIELD_GEN | SUB_BRIDGE);

    // 4. CapitalShip spawn patch sets prev_sub_alive_mask cleanly and zeros shield if ShieldGen offline
    let mut ship = CapitalShip::new(
        0,
        "VCS RESOLUTE",
        Faction::Vanguard,
        Vec3::new(0.0, 3600.0, -400.0),
        Vec3::new(0.0, 3600.0, 400.0),
    );
    apply_campaign_flagship_state(&mut ship, st);
    assert!((ship.hull - ship.max_hull * 0.50).abs() < 1e-2);
    assert_eq!(ship.shield, 0.0);
    assert!(ship.subsystems[0].destroyed); // ShieldGenerator
    assert!(ship.subsystems[1].destroyed); // Bridge
    assert!(!ship.subsystems[2].destroyed); // Engines
    assert!(!ship.subsystems[3].destroyed); // Turrets
    assert_eq!(ship.prev_sub_alive_mask, SUB_ENGINES | SUB_TURRETS);
    assert!(!ship.destroyed_notified);
}

#[test]
fn economy_operational_momentum_shipyard_flashpoints_and_no_drydock_lockout() {
    let mut state = CampaignState::new_campaign(
        42,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let n = state.galaxy.planet_count as usize;

    // Give player a Shipyard to test auto-repair
    let shipyard_idx = (0..n)
        .find(|&i| state.galaxy.planets[i].perk == Some(PlanetPerk::Shipyard))
        .expect("Medium sector must have Shipyard");
    state.owners[shipyard_idx] = PlanetOwner::Vanguard;

    // Pick an enemy/neutral Core world (2 sites) to test Operational Momentum
    let core_idx = (0..n)
        .find(|&i| {
            state.galaxy.planets[i].tier == PlanetTier::Core
                && state.owners[i] != PlanetOwner::Vanguard
        })
        .expect("Medium sector must have non-friendly Core world");
    state.owners[core_idx] = PlanetOwner::Dominion;
    state.ai_cooldown = 0;

    // Win Site 1 while player flagship gets crippled (0% hull, all 4 subs offline)
    let start_cr = state.credits;
    let r1 = resolve_battle_outcome(
        &mut state,
        BattleOutcome {
            planet_idx: core_idx as u8,
            site_idx: 0,
            player_won: true,
            retreated: false,
            player_score: 1_200, // 1200 / 4 = 300 -> capped at 220 CR bounty
            player_flagship_end: FlagshipStatus {
                hull_frac: 0.0,
                offline_sub_mask: SUB_SHIELD_GEN | SUB_BRIDGE | SUB_ENGINES | SUB_TURRETS,
            },
            enemy_flagship_end: FlagshipStatus {
                hull_frac: 0.65,
                offline_sub_mask: SUB_BRIDGE,
            },
            enemy_flagship_crippled: false,
            player_flagship_crippled: true,
        },
    );

    assert!(r1.site_captured);
    assert!(!r1.planet_captured);
    assert_eq!(state.owners[core_idx], PlanetOwner::Dominion);
    assert_eq!(state.site_masks[core_idx], 0b01);
    assert_eq!(r1.bounty_cr, 220);
    assert_eq!(r1.capture_bonus_cr, 0);
    assert_eq!(state.credits, start_cr + r1.total_cr);

    // Zero drydock lockout: emergency crews welded to 50% / 2 subs, then Shipyard repaired +25% + 1 sub!
    assert!((state.player_flagship.hull_frac - 0.75).abs() < 1e-4);
    assert_eq!(state.player_flagship.offline_sub_mask.count_ones(), 1);
    assert!((r1.shipyard_repaired_hull - 0.25).abs() < 1e-4);
    assert!(r1.shipyard_repaired_sub);
    assert_eq!(state.end_state, CampaignEndState::Ongoing);
    // Opportunistic enemy flashpoint triggered!
    assert!(state.defense_node.is_some());

    // Operational Momentum is active for Site 2 of core_idx!
    assert!(state.is_operational_momentum(core_idx, 1));
    let setup_s2 = build_battle_setup(&state, core_idx, 1).expect("setup valid");
    assert!(setup_s2.operational_momentum);
    assert!(matches!(
        setup_s2.frontline_mode,
        OwnershipRegime::FrontierScramble | OwnershipRegime::OffsetSkirmish
    ));
    assert!(setup_s2.enemy_ticket_delta < 0);

    // Defend the flashpoint first!
    let def_node = state.defense_node.unwrap();
    let def_setup = build_battle_setup(&state, def_node as usize, 0).expect("def setup");
    assert!(def_setup.is_defense);
    assert_eq!(def_setup.frontline_mode, OwnershipRegime::EntrenchedWar);
    assert!(def_setup.player_ticket_delta >= 25);

    let r_def = resolve_battle_outcome(
        &mut state,
        BattleOutcome {
            planet_idx: def_node,
            site_idx: 0,
            player_won: true,
            retreated: false,
            player_score: 400,
            player_flagship_end: FlagshipStatus::full(),
            enemy_flagship_end: FlagshipStatus {
                hull_frac: 0.0,
                offline_sub_mask: SUB_SHIELD_GEN | SUB_BRIDGE | SUB_ENGINES,
            },
            enemy_flagship_crippled: true,
            player_flagship_crippled: false,
        },
    );
    assert!(r_def.was_defense);
    assert_eq!(r_def.defense_bonus_cr, 75);
    assert_eq!(r_def.cripple_bonus_cr, 120);
    assert_eq!(state.defense_immune_node, Some(def_node));
    assert_eq!(state.defense_node, None);
    // Enemy flagship crippled -> skips 1 offensive raid & returns field-patched >= 50% / <= 2 subs
    assert!((state.enemy_flagship.hull_frac - 0.50).abs() < 1e-4);
    assert!(state.enemy_flagship.offline_sub_mask.count_ones() <= 2);

    // Now win Site 2 of core_idx -> planet flips to Vanguard & site_masks cleared!
    let r2 = resolve_battle_outcome(
        &mut state,
        BattleOutcome {
            planet_idx: core_idx as u8,
            site_idx: 1,
            player_won: true,
            retreated: false,
            player_score: 600,
            player_flagship_end: FlagshipStatus::full(),
            enemy_flagship_end: FlagshipStatus::full(),
            enemy_flagship_crippled: false,
            player_flagship_crippled: false,
        },
    );
    assert!(r2.planet_captured);
    assert_eq!(r2.capture_bonus_cr, 100);
    assert_eq!(state.owners[core_idx], PlanetOwner::Vanguard);
    assert_eq!(state.site_masks[core_idx], 0);

    // Test Defeat / Retreat salvage & break-orbit to nearest friendly world
    let enemy_target = (0..n)
        .find(|&i| state.owners[i] == PlanetOwner::Dominion)
        .unwrap();
    let r_ret = resolve_battle_outcome(
        &mut state,
        BattleOutcome {
            planet_idx: enemy_target as u8,
            site_idx: 0,
            player_won: false,
            retreated: true,
            player_score: 180, // 180/6 = 30 -> clamped to min 100 CR salvage
            player_flagship_end: FlagshipStatus {
                hull_frac: 0.80,
                offline_sub_mask: 0,
            },
            enemy_flagship_end: FlagshipStatus {
                hull_frac: 0.60,
                offline_sub_mask: SUB_SHIELD_GEN,
            },
            enemy_flagship_crippled: false,
            player_flagship_crippled: false,
        },
    );
    assert_eq!(r_ret.salvage_cr, 100);
    assert_eq!(
        state.owners[state.player_node as usize],
        PlanetOwner::Vanguard
    );
    assert!((state.enemy_flagship.hull_frac - 0.60).abs() < 1e-4);
    assert_eq!(state.enemy_flagship.offline_sub_mask, SUB_SHIELD_GEN);
}

#[test]
fn purchases_recruit_discount_perks_and_fleet_orders() {
    let mut state = CampaignState::new_campaign(
        777,
        SectorSize::Medium,
        CampaignDiff::Recruit,
        Faction::Vanguard,
    );
    // Recruit starts with +150 CR bonus (250 + 150 = 400 CR)
    assert_eq!(state.credits, 400);
    state.credits = 5_000;
    state.player_flagship = FlagshipStatus {
        hull_frac: 0.55,
        offline_sub_mask: SUB_BRIDGE | SUB_SHIELD_GEN,
    };

    // Recruit 0.75x repair discount: 75 -> 56, 100 -> 75
    assert!(buy_subsystem_repair(&mut state, SUB_BRIDGE));
    assert_eq!(state.credits, 5_000 - ((COST_SUBSYSTEM_REPAIR * 3) / 4));
    assert_eq!(state.player_flagship.offline_sub_mask, SUB_SHIELD_GEN);
    assert!(!buy_subsystem_repair(&mut state, SUB_BRIDGE)); // already online

    let before_hull_cr = state.credits;
    assert!(buy_hull_repair(&mut state));
    assert_eq!(state.credits, before_hull_cr - ((COST_HULL_REPAIR * 3) / 4));
    assert!((state.player_flagship.hull_frac - 0.90).abs() < 1e-4);

    // Licenses, MK II floor, and Fleet Orders
    let c0 = state.credits;
    assert!(buy_jet_license(&mut state));
    assert_eq!(state.credits, c0 - COST_JET_LICENSE);
    assert!(!buy_jet_license(&mut state));

    let c1 = state.credits;
    assert!(buy_elite_license(&mut state));
    assert_eq!(state.credits, c1 - COST_ELITE_LICENSE);

    let c2 = state.credits;
    assert!(buy_mk2_mastery(&mut state, 2));
    assert_eq!(state.credits, c2 - COST_MK2_MASTERY);
    let mastery = initial_class_mastery_from_mk2(state.mk2_mask);
    assert_eq!(mastery, [0, 0, 250, 0, 0, 0]);

    let c3 = state.credits;
    assert!(buy_fleet_order(&mut state, FleetOrders::REINFORCEMENTS));
    assert!(buy_fleet_order(&mut state, FleetOrders::ORBITAL_BARRAGE));
    assert!(buy_fleet_order(&mut state, FleetOrders::COVERT_SABOTAGE));
    assert_eq!(
        state.credits,
        c3 - COST_ORDER_REINFORCEMENTS - COST_ORDER_ORBITAL_BARRAGE - COST_ORDER_COVERT_SABOTAGE
    );

    // Verify Sensor Relay cp_bias + Covert Sabotage forces enemy ShieldGen offline with <= 2 subs
    let n = state.galaxy.planet_count as usize;
    let sensor_idx = (0..n)
        .find(|&i| state.galaxy.planets[i].perk == Some(PlanetPerk::SensorRelay))
        .unwrap();
    state.owners[sensor_idx] = PlanetOwner::Vanguard;
    state.enemy_flagship = FlagshipStatus {
        hull_frac: 0.70,
        offline_sub_mask: SUB_BRIDGE | SUB_ENGINES,
    };

    let target = (0..n)
        .find(|&i| state.owners[i] != PlanetOwner::Vanguard)
        .unwrap();
    let setup = build_battle_setup(&state, target, 0).expect("valid setup");
    assert_eq!(setup.cp_bias, 1);
    assert!(setup.unlocked_jet);
    assert!(setup.unlocked_elite);
    assert_eq!(setup.mk2_mask, 1 << 2);
    assert_ne!(setup.enemy_flagship.offline_sub_mask & SUB_SHIELD_GEN, 0);
    assert!(setup.enemy_flagship.offline_sub_mask.count_ones() <= 2);
}

#[test]
fn ai_tier_scaling_and_win_loss_conditions() {
    assert_eq!(compute_ai_tier(1, 10, CampaignDiff::Standard, false), 0);
    assert_eq!(compute_ai_tier(3, 10, CampaignDiff::Standard, false), 1);
    assert_eq!(compute_ai_tier(5, 10, CampaignDiff::Standard, false), 2);
    assert_eq!(compute_ai_tier(7, 10, CampaignDiff::Standard, false), 3);
    // Homeworld siege always tier 3
    assert_eq!(compute_ai_tier(1, 10, CampaignDiff::Recruit, true), 3);
    // Veteran escalates faster
    assert_eq!(compute_ai_tier(2, 10, CampaignDiff::Veteran, false), 1);
    assert_eq!(compute_ai_tier(4, 10, CampaignDiff::Veteran, false), 2);
    assert_eq!(compute_ai_tier(6, 10, CampaignDiff::Veteran, false), 3);

    // Win by capturing Enemy Homeworld
    let mut s_win_hw = CampaignState::new_campaign(
        99,
        SectorSize::Small,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let dom_h = s_win_hw.enemy_homeworld() as usize;
    s_win_hw.owners[dom_h] = PlanetOwner::Vanguard;
    assert_eq!(evaluate_end_state(&s_win_hw), CampaignEndState::Victory);

    // Win by liberating >= 75% of worlds WITHOUT capturing Enemy Homeworld
    let mut s_win_75 = CampaignState::new_campaign(
        101,
        SectorSize::Large,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let n = s_win_75.galaxy.planet_count as usize;
    let dom_h_lg = s_win_75.enemy_homeworld() as usize;
    let needed = (n * 3).div_ceil(4);
    let mut count = 0usize;
    for (i, owner) in s_win_75.owners.iter_mut().enumerate().take(n) {
        if i == dom_h_lg {
            *owner = PlanetOwner::Dominion;
        } else if count < needed {
            *owner = PlanetOwner::Vanguard;
            count += 1;
        } else {
            *owner = PlanetOwner::Dominion;
        }
    }
    assert_eq!(evaluate_end_state(&s_win_75), CampaignEndState::Victory);

    // Loss on Standard: losing Homeworld while still holding another world stays Ongoing;
    // losing all worlds triggers Defeat
    let mut s_loss_std = CampaignState::new_campaign(
        202,
        SectorSize::Small,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let van_h = s_loss_std.player_homeworld() as usize;
    s_loss_std.owners[van_h] = PlanetOwner::Dominion;
    assert!(s_loss_std.count_owned(PlanetOwner::Vanguard) >= 1);
    assert_eq!(evaluate_end_state(&s_loss_std), CampaignEndState::Ongoing);

    for o in s_loss_std
        .owners
        .iter_mut()
        .take(s_loss_std.galaxy.planet_count as usize)
    {
        *o = PlanetOwner::Dominion;
    }
    assert_eq!(evaluate_end_state(&s_loss_std), CampaignEndState::Defeat);

    // Loss on Veteran: losing Homeworld is instant Defeat even with other worlds held
    let mut s_loss_vet = CampaignState::new_campaign(
        202,
        SectorSize::Small,
        CampaignDiff::Veteran,
        Faction::Vanguard,
    );
    let van_h_v = s_loss_vet.player_homeworld() as usize;
    s_loss_vet.owners[van_h_v] = PlanetOwner::Dominion;
    assert!(s_loss_vet.count_owned(PlanetOwner::Vanguard) >= 1);
    assert_eq!(evaluate_end_state(&s_loss_vet), CampaignEndState::Defeat);
}

#[test]
fn save_v1_round_trip_and_strict_corruption_fallback() {
    for &(size, faction, seed) in &[
        (
            SectorSize::Small,
            Faction::Vanguard,
            0xDEAD_BEEF_CAFE_BABEu64,
        ),
        (
            SectorSize::Medium,
            Faction::Dominion,
            0x0123_4567_89AB_CDEFu64,
        ),
        (
            SectorSize::Large,
            Faction::Vanguard,
            0xFFFF_FFFF_0000_0042u64,
        ),
    ] {
        let mut state = CampaignState::new_campaign(seed, size, CampaignDiff::Veteran, faction);
        let n = state.galaxy.planet_count as usize;
        // Exercise all 3 ownership states + SITE_MASK + AI_TARGET_NODE + scars + unlocks + weapons + orders
        state.turn = 7;
        state.credits = 1_425;
        state.ai_tier = 2;
        state.ai_cooldown = 1;
        state.defense_node = Some(1);
        state.defense_immune_node = Some(2);
        state.ai_target_node = Some((n - 1) as u8);
        state.owners[0] = PlanetOwner::Neutral;
        state.owners[1] = PlanetOwner::Vanguard;
        state.owners[2] = PlanetOwner::Dominion;
        state.site_masks[1] = 0b01;
        state.site_masks[2] = 0b10;
        state.player_flagship = FlagshipStatus {
            hull_frac: 0.63,
            offline_sub_mask: SUB_BRIDGE | SUB_SHIELD_GEN,
        };
        state.enemy_flagship = FlagshipStatus {
            hull_frac: 0.81,
            offline_sub_mask: SUB_TURRETS,
        };
        state.unlock_mask = 0b11;
        state.mk2_mask = 0b10_1011;
        state.weapon_variants = [
            WeaponVariant::PrimaryB,
            WeaponVariant::PrimaryA,
            WeaponVariant::PrimaryB,
            WeaponVariant::PrimaryA,
            WeaponVariant::PrimaryB,
            WeaponVariant::PrimaryB,
        ];
        state.pending_orders =
            FleetOrders(FleetOrders::REINFORCEMENTS | FleetOrders::COVERT_SABOTAGE);

        let mut buf = [0u8; CAMPAIGN_SAVE_BUF_SIZE];
        let len = serialize_campaign_into(&state, &mut buf);
        assert!(
            len > 100 && len < 512,
            "unexpected save payload size: {len}"
        );
        assert!(buf[..len].iter().all(|&b| b.is_ascii()));

        let text = serialize_campaign(&state);
        assert_eq!(text.len(), len);

        let loaded = parse_campaign(&text).expect("valid V1 payload must parse cleanly");
        assert!(loaded.active);
        assert!(!loaded.persist_enabled);
        assert_eq!(loaded.galaxy.seed, seed);
        assert_eq!(loaded.galaxy.size_class, size);
        assert_eq!(loaded.galaxy.planet_count, state.galaxy.planet_count);
        assert_eq!(loaded.diff, CampaignDiff::Veteran);
        assert_eq!(loaded.player_faction, faction);
        assert_eq!(loaded.turn, 7);
        assert_eq!(loaded.credits, 1_425);
        assert_eq!(loaded.ai_tier, 2);
        assert_eq!(loaded.ai_cooldown, 1);
        assert_eq!(loaded.player_node, state.player_node);
        assert_eq!(loaded.enemy_node, state.enemy_node);
        assert_eq!(loaded.defense_node, Some(1));
        assert_eq!(loaded.defense_immune_node, Some(2));
        assert_eq!(loaded.ai_target_node, Some((n - 1) as u8));
        assert_eq!(loaded.owners[..n], state.owners[..n]);
        assert_eq!(loaded.site_masks[..n], state.site_masks[..n]);
        assert!((loaded.player_flagship.hull_frac - 0.63).abs() < 1e-4);
        assert_eq!(
            loaded.player_flagship.offline_sub_mask,
            SUB_BRIDGE | SUB_SHIELD_GEN
        );
        assert!((loaded.enemy_flagship.hull_frac - 0.81).abs() < 1e-4);
        assert_eq!(loaded.enemy_flagship.offline_sub_mask, SUB_TURRETS);
        assert_eq!(loaded.unlock_mask, 0b11);
        assert_eq!(loaded.mk2_mask, 0b10_1011);
        assert_eq!(loaded.weapon_variants, state.weapon_variants);
        assert_eq!(loaded.pending_orders, state.pending_orders);
    }

    // Strict validation & corruption rejection (must return None, never panic)
    let base = CampaignState::new_campaign(
        0x55AA_1234,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let valid_text = serialize_campaign(&base);

    assert!(parse_campaign("").is_none());
    assert!(parse_campaign("GARBAGE LINE WITHOUT EQUALS\n").is_none());
    assert!(parse_campaign(&valid_text.replace("OF_CAMP=V1", "OF_CAMP=V2")).is_none());
    assert!(
        parse_campaign(&valid_text.replace(&format!("GALAXY_VER={GALAXY_VER}"), "GALAXY_VER=99"))
            .is_none()
    );
    assert!(
        parse_campaign(&valid_text.replace(
            &format!("PLANET_COUNT={}", base.galaxy.planet_count),
            "PLANET_COUNT=23"
        ))
        .is_none()
    );
    assert!(parse_campaign(&format!("{valid_text}UNKNOWN_KEY=123\n")).is_none());
    assert!(parse_campaign(&valid_text.replace("SEED=55AA1234", "SEED=ZZZZ")).is_none());
    assert!(parse_campaign(&valid_text.replace("PLAYER_NODE=", "PLAYER_NODE=99")).is_none());
    assert!(parse_campaign(&valid_text.replace("P_HULL_PCT=100", "P_HULL_PCT=150")).is_none());
    assert!(parse_campaign(&valid_text.replace("P_SUB_MASK=0", "P_SUB_MASK=31")).is_none());
    assert!(parse_campaign(&valid_text.replace("WEAP.0=0", "WEAP.0=2")).is_none());
    assert!(parse_campaign(&valid_text.replace("DIFF=1", "DIFF=9")).is_none());
    // Invalid 2-bit owner (0b11) in OWNED_MASK must be rejected
    let corrupt_owner = valid_text
        .lines()
        .map(|l| {
            if l.starts_with("OWNED_MASK=") {
                "OWNED_MASK=3"
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(parse_campaign(&corrupt_owner).is_none());
}

#[test]
fn simulation_rebuild_map_preserves_campaign_and_persist_enabled_and_defaults_safe() {
    let mut sim = Simulation::new(42);
    assert!(!sim.campaign.active);
    assert!(!sim.campaign.persist_enabled);

    sim.campaign = CampaignState::new_campaign(
        0x1234_5678_9ABC_DEF0,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Dominion,
    );
    sim.campaign.credits = 777;
    sim.campaign.persist_enabled = true;
    sim.campaign.dirty = true;
    sim.campaign.unlock_mask = 0b01;

    sim.rebuild_map(99, MapOverrides::default(), GamePhase::Playing);

    assert!(sim.campaign.active);
    assert!(sim.campaign.persist_enabled);
    assert!(sim.campaign.dirty);
    assert_eq!(sim.campaign.credits, 777);
    assert_eq!(sim.campaign.galaxy.seed, 0x1234_5678_9ABC_DEF0);
    assert_eq!(sim.campaign.player_faction, Faction::Dominion);
    assert_eq!(sim.campaign.unlock_mask, 0b01);
}

#[test]
fn ignoring_defense_flashpoint_flips_undefended_world_and_large_pulse_fortifies() {
    let mut state = CampaignState::new_campaign(
        0xBEEF_4444,
        SectorSize::Large,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let n = state.galaxy.planet_count as usize;
    let player_home = state.player_homeworld() as usize;
    let friendly_frontier = (0..n)
        .find(|&i| i != player_home && state.owners[i] == PlanetOwner::Vanguard)
        .expect("must have starting friendly frontier");
    let neutral_world = (0..n)
        .find(|&i| state.owners[i] == PlanetOwner::Neutral)
        .expect("must have neutral world");

    state.defense_node = Some(friendly_frontier as u8);
    state.turn = 3; // Next battle is turn 4 -> triggers Large mid-game AI pulse!

    let report = resolve_battle_outcome(
        &mut state,
        BattleOutcome {
            planet_idx: neutral_world as u8,
            site_idx: 0,
            player_won: true,
            retreated: false,
            player_score: 500,
            player_flagship_end: FlagshipStatus::full(),
            enemy_flagship_end: FlagshipStatus::full(),
            enemy_flagship_crippled: false,
            player_flagship_crippled: false,
        },
    );

    assert_eq!(report.lost_undefended_node, Some(friendly_frontier as u8));
    assert_eq!(state.owners[friendly_frontier], PlanetOwner::Dominion);
    assert_ne!(
        state.fortified_mask, 0,
        "Large turn 4 must fortify 1 AI Frontier"
    );
    let fortified_idx = state.fortified_mask.trailing_zeros() as usize;
    let setup = build_battle_setup(&state, fortified_idx, 0).expect("setup valid");
    assert_eq!(setup.frontline_mode, OwnershipRegime::EntrenchedWar);
}

#[test]
fn slice1_polish_cripple_cooldown_saturates_and_fortified_mask_persists_with_v1_compat() {
    // 1. Crippling enemy flagship during a defense battle still adds +1 raid cooldown (capped at 4)
    let mut state = CampaignState::new_campaign(
        0x7777_8888,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let home = state.player_homeworld();
    state.defense_node = Some(home);
    state.ai_cooldown = 1;
    let _ = resolve_battle_outcome(
        &mut state,
        BattleOutcome {
            planet_idx: home,
            site_idx: 0,
            player_won: true,
            retreated: false,
            player_score: 400,
            player_flagship_end: FlagshipStatus::full(),
            enemy_flagship_end: FlagshipStatus {
                hull_frac: 0.0,
                offline_sub_mask: super::SUB_ALL_MASK,
            },
            enemy_flagship_crippled: true,
            player_flagship_crippled: false,
        },
    );
    assert!(
        state.defense_node.is_none() && state.ai_cooldown >= 1,
        "crippling during defense must grant +1 skipped raid, got cooldown={}",
        state.ai_cooldown
    );

    // Saturation cap at 4
    state.ai_cooldown = 4;
    let target = (0..state.galaxy.planet_count as usize)
        .find(|&i| state.owners[i] == PlanetOwner::Neutral)
        .expect("neutral world");
    let _ = resolve_battle_outcome(
        &mut state,
        BattleOutcome {
            planet_idx: target as u8,
            site_idx: 0,
            player_won: true,
            retreated: false,
            player_score: 200,
            player_flagship_end: FlagshipStatus::full(),
            enemy_flagship_end: FlagshipStatus {
                hull_frac: 0.0,
                offline_sub_mask: super::SUB_ALL_MASK,
            },
            enemy_flagship_crippled: true,
            player_flagship_crippled: false,
        },
    );
    assert!(state.ai_cooldown <= 4);

    // 2. FORTIFIED_MASK round-trips in V1 save and missing key defaults cleanly to 0
    state.fortified_mask = 0b0010_0101;
    let saved = serialize_campaign(&state);
    assert!(saved.contains("FORTIFIED_MASK=25\n"));
    let loaded = parse_campaign(&saved).expect("FORTIFIED_MASK save must parse");
    assert_eq!(loaded.fortified_mask, 0b0010_0101);

    let legacy_v1: String = saved
        .lines()
        .filter(|l| !l.starts_with("FORTIFIED_MASK="))
        .collect::<Vec<_>>()
        .join("\n");
    let loaded_legacy =
        parse_campaign(&legacy_v1).expect("legacy V1 without FORTIFIED_MASK must parse");
    assert_eq!(loaded_legacy.fortified_mask, 0);
}

#[test]
fn hub_n24_stress_budget_lights_instances_hud_quads_and_sector_bounds() {
    use super::{CampaignHubState, MAX_LANES};
    use crate::math::TAU;
    use crate::render::hud::build_hud_quads;
    use crate::sim::Simulation;
    use crate::terrain_math::BiomeId;
    use crate::types::{GamePhase, TelemetrySnapshot};
    let _ = CampaignHubState::default();

    let mut sim = Simulation::new(42);
    sim.start_new_campaign(
        0x2424_2424,
        SectorSize::Large,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );

    // Populate a maximal N = MAX_PLANETS (24) worst-case sector (rings, max asteroid belts,
    // 36 hyperlanes, active distress raid, flagship scars) strictly inside r <= 3,200 m!
    sim.campaign.galaxy.planet_count = MAX_PLANETS as u8;
    for i in 0..MAX_PLANETS {
        let ang = (i as f32 / MAX_PLANETS as f32) * TAU;
        let ring_r = if i % 2 == 0 { 1_350.0 } else { 2_850.0 };
        let y = ((i % 5) as f32 - 2.0) * 140.0;
        let mut p = sim.campaign.galaxy.planets[i % 13];
        p.id = i as u8;
        p.pos = Vec3::new(ang.cos() * ring_r, y, ang.sin() * ring_r);
        p.radius_m = 110.0 + ((i % 4) as f32) * 28.0;
        p.has_ring = i % 2 == 0;
        p.asteroid_belt_count = 18;
        p.biome = BiomeId::ALL[i % BiomeId::ALL.len()];
        p.site_count = if i % 3 == 0 { 2 } else { 1 };
        p.tier = if i == 0 || i == 12 {
            PlanetTier::Homeworld
        } else if i % 4 == 0 {
            PlanetTier::Core
        } else {
            PlanetTier::Frontier
        };
        sim.campaign.galaxy.planets[i] = p;
        sim.campaign.owners[i] = match i % 3 {
            0 => PlanetOwner::Vanguard,
            1 => PlanetOwner::Dominion,
            _ => PlanetOwner::Neutral,
        };
        assert!(
            p.pos.length() <= SECTOR_MAX_RADIUS_M,
            "planet {i} exceeds 3200 m sector radius"
        );
    }
    let mut lane_idx = 0usize;
    for i in 0..MAX_PLANETS {
        if lane_idx < MAX_LANES {
            sim.campaign.galaxy.lanes[lane_idx] = (i as u8, ((i + 1) % MAX_PLANETS) as u8);
            lane_idx += 1;
        }
        if i % 2 == 0 && lane_idx < MAX_LANES {
            sim.campaign.galaxy.lanes[lane_idx] = (i as u8, ((i + 4) % MAX_PLANETS) as u8);
            lane_idx += 1;
        }
    }
    sim.campaign.galaxy.lane_count = lane_idx as u8;
    sim.campaign.defense_node = Some(1);
    sim.campaign.player_flagship = FlagshipStatus {
        hull_frac: 0.65,
        offline_sub_mask: SUB_BRIDGE | SUB_ENGINES,
    };
    sim.campaign_ui.map_open = false;
    sim.campaign_ui.entry_open = false;
    sim.campaign_ui
        .hub
        .spawn_at_planet(&sim.campaign, sim.campaign.player_node);
    sim.campaign_ui.hovered_node = Some(1);

    let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
    assert_eq!(snap.hud.game_phase, GamePhase::Campaign);
    let total_instances = snap.opaque.len() + snap.additive.len();
    assert!(
        snap.lights.len() <= 20,
        "N=24 hub point lights {} exceeded 20 budget",
        snap.lights.len()
    );
    assert!(
        total_instances < 400,
        "N=24 hub instances {total_instances} exceeded 400 budget (opaque={}, additive={})",
        snap.opaque.len(),
        snap.additive.len()
    );
    assert!(
        snap.camera_altitude >= 3_500.0,
        "3D hub must render deep-space sky & stars"
    );

    let mut quads = Vec::new();
    build_hud_quads(&snap.hud, snap.camera_eye, 1280.0, 720.0, 1.0, &mut quads);
    assert!(
        quads.len() < 400,
        "N=24 hub HUD quads {} exceeded 400 budget",
        quads.len()
    );
}

#[test]
fn hub_slipstream_lane_boost_and_free_roam_auto_bank_and_rim_clamp() {
    use super::CampaignHubState;
    use crate::types::{InputState, Key};

    let state = CampaignState::new_campaign(
        0x5511_9922,
        SectorSize::Medium,
        CampaignDiff::Standard,
        Faction::Vanguard,
    );
    let mut hub = CampaignHubState::default();
    let (a, b) = state.galaxy.lanes[0];
    let pa = state.galaxy.planets[a as usize].pos;
    let pb = state.galaxy.planets[b as usize].pos;
    let mid = (pa + pb) * 0.5;

    // 1. Place ship right on hyperlane midpoint -> slipstream activates & boosts speed > 1.8x base
    hub.spawn_at_planet(&state, a);
    hub.ship_pos = mid;
    let mut input = InputState::default();
    input.set_key(Key::W, true);
    for _ in 0..90 {
        let _ = hub.step(1.0 / 60.0, &state, &input, b, false, 1280.0, 720.0, 1.0);
        hub.ship_pos = mid; // stay inside lane corridor while accelerating
    }
    assert!(hub.in_slipstream, "must detect slipstream hyperlane");
    let slip_speed = hub.ship_speed;
    assert!(
        slip_speed > 440.0,
        "2.2x slipstream cruise expected > 440 m/s, got {slip_speed:.1}"
    );

    // 2. Arcade auto-bank on A/D yaw + sector rim clamp <= 3,200 m
    hub.ship_pos = Vec3::new(3_195.0, 0.0, 0.0);
    hub.ship_yaw = -core::f32::consts::FRAC_PI_2; // facing +X
    input.set_key(Key::A, true);
    for _ in 0..20 {
        let _ = hub.step(1.0 / 60.0, &state, &input, b, false, 1280.0, 720.0, 1.0);
    }
    assert!(
        hub.ship_bank.abs() > 0.12,
        "A/D yaw must auto-bank fighter smoothly, got bank={}",
        hub.ship_bank
    );
    assert!(
        hub.ship_pos.length() <= SECTOR_MAX_RADIUS_M + 1e-3,
        "free-roam hub must keep fighter inside r <= 3200 m, got {}",
        hub.ship_pos.length()
    );
}
