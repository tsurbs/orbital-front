//! Zero-crate, zero-`core::fmt`, zero-`flt2dec` pure-ASCII `V1` persistence for Galactic
//! Campaign Mode (PRD 069 Section 7).
//!
//! Uses a fixed `[u8; 1024]` stack buffer, reuses `controls::{push_bytes, push_u32_ascii,
//! parse_u32_ascii}`, and regenerates the `Galaxy` deterministically on load from
//! `(SEED, SIZE_CLASS)` with strict schema & range validation.

use crate::campaign::CampaignState;
use crate::campaign::galaxy::{GALAXY_VER, MAX_PLANETS, PlanetOwner, SectorSize, generate_galaxy};
use crate::campaign::rules::{
    CampaignDiff, FlagshipStatus, FleetOrders, SUB_ALL_MASK, evaluate_end_state, pack_owned_mask,
    pack_site_mask,
};
use crate::controls::{parse_u32_ascii, push_bytes, push_u32_ascii};
use crate::types::{Faction, WeaponVariant};

pub const CAMPAIGN_SAVE_BUF_SIZE: usize = 1024;
const NODE_NONE: u32 = 255;

#[inline(never)]
pub(crate) fn push_hex_u64(out: &mut [u8], pos: &mut usize, mut val: u64) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut digits = [0u8; 16];
    let mut n = 0usize;
    if val == 0 {
        digits[0] = b'0';
        n = 1;
    } else {
        while val > 0 && n < digits.len() {
            digits[n] = HEX[(val & 0xF) as usize];
            val >>= 4;
            n += 1;
        }
    }
    while n > 0 {
        n -= 1;
        if *pos < out.len() {
            out[*pos] = digits[n];
            *pos += 1;
        }
    }
}

#[inline(never)]
pub(crate) fn parse_hex_u64(s: &str) -> Option<u64> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 16 {
        return None;
    }
    let mut acc = 0u64;
    for &b in bytes {
        let nib = match b {
            b'0'..=b'9' => (b - b'0') as u64,
            b'A'..=b'F' => (b - b'A' + 10) as u64,
            b'a'..=b'f' => (b - b'a' + 10) as u64,
            _ => return None,
        };
        acc = (acc << 4) | nib;
    }
    Some(acc)
}

#[inline]
fn push_kv_u32(out: &mut [u8], pos: &mut usize, key: &[u8], val: u32) {
    push_bytes(out, pos, key);
    push_bytes(out, pos, b"=");
    push_u32_ascii(out, pos, val);
    push_bytes(out, pos, b"\n");
}

#[inline]
fn push_kv_hex64(out: &mut [u8], pos: &mut usize, key: &[u8], val: u64) {
    push_bytes(out, pos, key);
    push_bytes(out, pos, b"=");
    push_hex_u64(out, pos, val);
    push_bytes(out, pos, b"\n");
}

/// Serializes `state` into a fixed pure-ASCII `V1` payload without heap allocation, `serde`,
/// `core::fmt`, or `flt2dec`. Returns the number of bytes written (`< 420 B` typical).
#[inline(never)]
pub fn serialize_campaign_into(state: &CampaignState, out: &mut [u8]) -> usize {
    let mut pos = 0usize;
    let n = (state.galaxy.planet_count as usize).min(MAX_PLANETS);
    let owned_mask = pack_owned_mask(&state.owners, n);
    let site_mask = pack_site_mask(&state.site_masks, n);
    let faction_u32 = match state.player_faction {
        Faction::Dominion => 1u32,
        Faction::Vanguard | Faction::Neutral => 0u32,
    };

    push_bytes(out, &mut pos, b"OF_CAMP=V1\n");
    push_kv_u32(out, &mut pos, b"GALAXY_VER", GALAXY_VER);
    push_kv_hex64(out, &mut pos, b"SEED", state.galaxy.seed);
    push_kv_u32(out, &mut pos, b"SIZE_CLASS", state.galaxy.size_class as u32);
    push_kv_u32(out, &mut pos, b"PLANET_COUNT", n as u32);
    push_kv_u32(out, &mut pos, b"DIFF", state.diff as u32);
    push_kv_u32(out, &mut pos, b"FACTION", faction_u32);
    push_kv_u32(out, &mut pos, b"TURN", state.turn.min(999_999));
    push_kv_u32(out, &mut pos, b"CREDITS", state.credits.min(999_999));
    push_kv_u32(out, &mut pos, b"AI_TIER", (state.ai_tier as u32).min(3));
    push_kv_u32(out, &mut pos, b"AI_COOLDOWN", state.ai_cooldown as u32);
    push_kv_u32(out, &mut pos, b"PLAYER_NODE", state.player_node as u32);
    push_kv_u32(out, &mut pos, b"ENEMY_NODE", state.enemy_node as u32);
    push_kv_u32(
        out,
        &mut pos,
        b"DEFENSE_NODE",
        state.defense_node.map_or(NODE_NONE, u32::from),
    );
    push_kv_u32(
        out,
        &mut pos,
        b"DEFENSE_IMMUNE_NODE",
        state.defense_immune_node.map_or(NODE_NONE, u32::from),
    );
    push_kv_u32(
        out,
        &mut pos,
        b"AI_TARGET_NODE",
        state.ai_target_node.map_or(NODE_NONE, u32::from),
    );
    push_kv_hex64(out, &mut pos, b"OWNED_MASK", owned_mask);
    push_kv_hex64(out, &mut pos, b"SITE_MASK", site_mask);
    if state.fortified_mask != 0 {
        push_kv_hex64(
            out,
            &mut pos,
            b"FORTIFIED_MASK",
            state.fortified_mask as u64,
        );
    }
    push_kv_u32(
        out,
        &mut pos,
        b"P_HULL_PCT",
        state.player_flagship.hull_pct() as u32,
    );
    push_kv_u32(
        out,
        &mut pos,
        b"P_SUB_MASK",
        (state.player_flagship.offline_sub_mask & SUB_ALL_MASK) as u32,
    );
    push_kv_u32(
        out,
        &mut pos,
        b"E_HULL_PCT",
        state.enemy_flagship.hull_pct() as u32,
    );
    push_kv_u32(
        out,
        &mut pos,
        b"E_SUB_MASK",
        (state.enemy_flagship.offline_sub_mask & SUB_ALL_MASK) as u32,
    );
    push_kv_u32(
        out,
        &mut pos,
        b"UNLOCK_MASK",
        (state.unlock_mask & 0b11) as u32,
    );
    push_kv_u32(
        out,
        &mut pos,
        b"MK2_MASK",
        (state.mk2_mask & 0b0011_1111) as u32,
    );
    for (slot, variant) in state.weapon_variants.iter().enumerate() {
        push_bytes(out, &mut pos, b"WEAP.");
        push_u32_ascii(out, &mut pos, slot as u32);
        push_bytes(out, &mut pos, b"=");
        push_u32_ascii(out, &mut pos, variant.index() as u32);
        push_bytes(out, &mut pos, b"\n");
    }
    push_kv_u32(
        out,
        &mut pos,
        b"PENDING_ORDERS",
        state.pending_orders.bits() as u32,
    );
    pos
}

/// Serializes `state` into a compact ASCII `String` (`< 420 B` payload).
#[inline(never)]
pub fn serialize_campaign(state: &CampaignState) -> String {
    let mut buf = [0u8; CAMPAIGN_SAVE_BUF_SIZE];
    let len = serialize_campaign_into(state, &mut buf);
    core::str::from_utf8(&buf[..len]).unwrap_or("").to_string()
}

#[inline]
fn validate_opt_node(raw: u32, planet_count: u8) -> Option<Option<u8>> {
    if raw == NODE_NONE {
        Some(None)
    } else if raw < planet_count as u32 {
        Some(Some(raw as u8))
    } else {
        None
    }
}

/// Parses and strictly validates a `V1` campaign save string, regenerating the galaxy from
/// `(SEED, SIZE_CLASS)` and returning `None` cleanly on any version mismatch, unknown/corrupt
/// line, or out-of-range field (never panics).
#[inline(never)]
pub fn parse_campaign(text: &str) -> Option<CampaignState> {
    let mut has_header = false;
    let mut galaxy_ver: Option<u32> = None;
    let mut seed: Option<u64> = None;
    let mut size_class: Option<SectorSize> = None;
    let mut planet_count: Option<u8> = None;
    let mut diff: Option<CampaignDiff> = None;
    let mut faction: Option<Faction> = None;
    let mut turn: Option<u32> = None;
    let mut credits: Option<u32> = None;
    let mut ai_tier: Option<u8> = None;
    let mut ai_cooldown: Option<u8> = None;
    let mut player_node: Option<u32> = None;
    let mut enemy_node: Option<u32> = None;
    let mut defense_node: Option<u32> = None;
    let mut defense_immune_node: Option<u32> = None;
    let mut ai_target_node: Option<u32> = None;
    let mut owned_mask: Option<u64> = None;
    let mut site_mask: Option<u64> = None;
    let mut fortified_mask: u32 = 0;
    let mut p_hull_pct: Option<u32> = None;
    let mut p_sub_mask: Option<u32> = None;
    let mut e_hull_pct: Option<u32> = None;
    let mut e_sub_mask: Option<u32> = None;
    let mut unlock_mask: Option<u32> = None;
    let mut mk2_mask: Option<u32> = None;
    let mut weapon_variants = [WeaponVariant::PrimaryA; 6];
    let mut pending_orders: Option<u32> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, val) = line.split_once('=')?;
        let key = key.trim();
        let val = val.trim();

        match key {
            "OF_CAMP" => {
                if val != "V1" {
                    return None;
                }
                has_header = true;
            }
            "GALAXY_VER" => {
                let v = parse_u32_ascii(val)?;
                if v != GALAXY_VER {
                    return None;
                }
                galaxy_ver = Some(v);
            }
            "SEED" => {
                seed = Some(parse_hex_u64(val)?);
            }
            "SIZE_CLASS" => {
                let v = parse_u32_ascii(val)?;
                size_class = Some(SectorSize::from_u8(u8::try_from(v).ok()?)?);
            }
            "PLANET_COUNT" => {
                let v = parse_u32_ascii(val)?;
                if !(5..=MAX_PLANETS as u32).contains(&v) {
                    return None;
                }
                planet_count = Some(v as u8);
            }
            "DIFF" => {
                let v = parse_u32_ascii(val)?;
                diff = Some(CampaignDiff::from_u8(u8::try_from(v).ok()?)?);
            }
            "FACTION" => {
                let v = parse_u32_ascii(val)?;
                faction = Some(match v {
                    0 => Faction::Vanguard,
                    1 => Faction::Dominion,
                    _ => return None,
                });
            }
            "TURN" => {
                turn = Some(parse_u32_ascii(val)?);
            }
            "CREDITS" => {
                credits = Some(parse_u32_ascii(val)?);
            }
            "AI_TIER" => {
                let v = parse_u32_ascii(val)?;
                if v > 3 {
                    return None;
                }
                ai_tier = Some(v as u8);
            }
            "AI_COOLDOWN" => {
                let v = parse_u32_ascii(val)?;
                if v > 255 {
                    return None;
                }
                ai_cooldown = Some(v as u8);
            }
            "PLAYER_NODE" => {
                player_node = Some(parse_u32_ascii(val)?);
            }
            "ENEMY_NODE" => {
                enemy_node = Some(parse_u32_ascii(val)?);
            }
            "DEFENSE_NODE" => {
                defense_node = Some(parse_u32_ascii(val)?);
            }
            "DEFENSE_IMMUNE_NODE" => {
                defense_immune_node = Some(parse_u32_ascii(val)?);
            }
            "AI_TARGET_NODE" => {
                ai_target_node = Some(parse_u32_ascii(val)?);
            }
            "OWNED_MASK" => {
                owned_mask = Some(parse_hex_u64(val)?);
            }
            "SITE_MASK" => {
                site_mask = Some(parse_hex_u64(val)?);
            }
            "FORTIFIED_MASK" => {
                let v = parse_hex_u64(val)?;
                if v > u32::MAX as u64 {
                    return None;
                }
                fortified_mask = v as u32;
            }
            "P_HULL_PCT" => {
                let v = parse_u32_ascii(val)?;
                if v > 100 {
                    return None;
                }
                p_hull_pct = Some(v);
            }
            "P_SUB_MASK" => {
                let v = parse_u32_ascii(val)?;
                if v > SUB_ALL_MASK as u32 {
                    return None;
                }
                p_sub_mask = Some(v);
            }
            "E_HULL_PCT" => {
                let v = parse_u32_ascii(val)?;
                if v > 100 {
                    return None;
                }
                e_hull_pct = Some(v);
            }
            "E_SUB_MASK" => {
                let v = parse_u32_ascii(val)?;
                if v > SUB_ALL_MASK as u32 {
                    return None;
                }
                e_sub_mask = Some(v);
            }
            "UNLOCK_MASK" => {
                let v = parse_u32_ascii(val)?;
                if v > 0b11 {
                    return None;
                }
                unlock_mask = Some(v);
            }
            "MK2_MASK" => {
                let v = parse_u32_ascii(val)?;
                if v > 0b0011_1111 {
                    return None;
                }
                mk2_mask = Some(v);
            }
            "PENDING_ORDERS" => {
                let v = parse_u32_ascii(val)?;
                if v > FleetOrders::ALL_MASK as u32 {
                    return None;
                }
                pending_orders = Some(v);
            }
            _ => {
                let slot_str = key.strip_prefix("WEAP.")?;
                let slot = parse_u32_ascii(slot_str)? as usize;
                if slot >= 6 {
                    return None;
                }
                let v = parse_u32_ascii(val)?;
                weapon_variants[slot] = match v {
                    0 => WeaponVariant::PrimaryA,
                    1 => WeaponVariant::PrimaryB,
                    _ => return None,
                };
            }
        }
    }

    if !has_header || galaxy_ver != Some(GALAXY_VER) {
        return None;
    }

    let seed = seed?;
    let size_class = size_class?;
    let saved_planet_count = planet_count?;
    let diff = diff?;
    let player_faction = faction?;
    let owned_mask = owned_mask?;
    let site_mask = site_mask?;

    let galaxy = generate_galaxy(seed, size_class);
    if galaxy.planet_count != saved_planet_count {
        return None;
    }

    let p_node = player_node?;
    let e_node = enemy_node?;
    if p_node >= saved_planet_count as u32 || e_node >= saved_planet_count as u32 {
        return None;
    }
    let def_node = validate_opt_node(defense_node.unwrap_or(NODE_NONE), saved_planet_count)?;
    let def_immune =
        validate_opt_node(defense_immune_node.unwrap_or(NODE_NONE), saved_planet_count)?;
    let ai_target = validate_opt_node(ai_target_node.unwrap_or(NODE_NONE), saved_planet_count)?;

    let mut owners = [PlanetOwner::Neutral; MAX_PLANETS];
    let mut site_masks = [0u8; MAX_PLANETS];
    let n = saved_planet_count as usize;
    for i in 0..n {
        let bits = ((owned_mask >> (i * 2)) & 0b11) as u8;
        owners[i] = PlanetOwner::from_bits(bits)?;
        site_masks[i] = ((site_mask >> (i * 2)) & 0b11) as u8;
    }

    let mut state = CampaignState {
        active: true,
        persist_enabled: false,
        dirty: false,
        galaxy,
        diff,
        player_faction,
        turn: turn.unwrap_or(0),
        credits: credits.unwrap_or(size_class.starting_credits()),
        ai_tier: ai_tier.unwrap_or(0),
        ai_cooldown: ai_cooldown.unwrap_or(size_class.ai_raid_cooldown()),
        player_node: p_node as u8,
        enemy_node: e_node as u8,
        defense_node: def_node,
        defense_immune_node: def_immune,
        ai_target_node: ai_target,
        owners,
        site_masks,
        fortified_mask: fortified_mask & ((1u32 << n.min(MAX_PLANETS)) - 1),
        player_flagship: FlagshipStatus {
            hull_frac: (p_hull_pct.unwrap_or(100) as f32) * 0.01,
            offline_sub_mask: (p_sub_mask.unwrap_or(0) as u8) & SUB_ALL_MASK,
        },
        enemy_flagship: FlagshipStatus {
            hull_frac: (e_hull_pct.unwrap_or(100) as f32) * 0.01,
            offline_sub_mask: (e_sub_mask.unwrap_or(0) as u8) & SUB_ALL_MASK,
        },
        unlock_mask: (unlock_mask.unwrap_or(0) as u8) & 0b11,
        mk2_mask: (mk2_mask.unwrap_or(0) as u8) & 0b0011_1111,
        weapon_variants,
        pending_orders: FleetOrders::from_bits_truncate(pending_orders.unwrap_or(0) as u8),
        warp: Default::default(),
        end_state: Default::default(),
        last_report: None,
        active_battle: None,
    };
    state.end_state = evaluate_end_state(&state);
    Some(state)
}

// ============================================================================
// Native / Android File Load & Save Helpers (Never Called Automatically in Tests)
// ============================================================================

#[cfg(not(target_arch = "wasm32"))]
#[inline(never)]
pub fn native_campaign_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME")?;
    if home.is_empty() {
        return None;
    }
    let mut path = std::path::PathBuf::from(home);
    path.push(".config");
    path.push("orbital-front");
    path.push("campaign.cfg");
    Some(path)
}

#[cfg(not(target_arch = "wasm32"))]
#[inline(never)]
pub fn load_campaign_from_path(path: &std::path::Path) -> Option<CampaignState> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_campaign(&text)
}

#[cfg(not(target_arch = "wasm32"))]
#[inline(never)]
pub fn save_campaign_to_path(state: &CampaignState, path: &std::path::Path) -> bool {
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    let mut buf = [0u8; CAMPAIGN_SAVE_BUF_SIZE];
    let len = serialize_campaign_into(state, &mut buf);
    std::fs::write(path, &buf[..len]).is_ok()
}

#[cfg(not(target_arch = "wasm32"))]
#[inline(never)]
pub fn load_native_campaign() -> Option<CampaignState> {
    let path = native_campaign_path()?;
    load_campaign_from_path(&path)
}

#[cfg(not(target_arch = "wasm32"))]
#[inline(never)]
pub fn save_native_campaign(state: &CampaignState) -> bool {
    let Some(path) = native_campaign_path() else {
        return false;
    };
    save_campaign_to_path(state, &path)
}
