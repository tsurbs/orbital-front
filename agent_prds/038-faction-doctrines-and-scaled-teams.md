# PRD 038: Asymmetric Faction Doctrines, Playable Side Toggle & Scaled Teams

## Summary
Gives **Vanguard Coalition** and **Iron Dominion** distinct combat identities ("Shields, Precision, Flexibility" vs. "Armor, Firepower, Aggression"), scales battlefield rosters and ticket pools dynamically with `MapSize` (`Small` / `Medium` / `Large`), and makes **both factions playable** from the Title screen (`[F] SIDE` / Xbox `LB`) and CLI (`--faction vanguard|dominion`) with full HUD, IFF, respawn, cruiser boarding, and Victory/Defeat inversion.

## Non-Goals & Guardrails
- Curated crates only (`glam`, `fastrand`, `pico-args`, `bytemuck`, `objc2-*`).
- `0` `objc_msgSend`, `0` `core::num::flt2dec`, pure uppercase ASCII HUD (`32..=95`).
- Zero per-frame hot-loop heap allocations and zero new Metal shaders.
- Centralize doctrine tables, roster tables, and faction helpers in `src/world/factions.rs` to minimize merge conflicts with sibling PRs.

## 1. Asymmetric Faction Doctrines (`src/world/factions.rs`)
`FactionProfile::for_faction(f: Faction) -> &'static FactionProfile` defines:

| Stat | Vanguard Coalition | Iron Dominion | Neutral |
|---|---:|---:|---:|
| `hp_mul` | `1.00` | `1.15` | `1.00` |
| `shield_mul` | `1.25` | `0.75` | `1.00` |
| `shield_regen_delay` (s) | `2.6` | `3.6` | `3.2` |
| `shield_regen_rate` (SHD/s) | `16.0` | `11.0` | `12.0` |
| `sprint_mul` | `1.00` | `1.05` | `1.00` |
| `spread_mul` | `0.88` | `1.08` | `1.00` |
| `heat_cool_mul` | `1.12` | `0.94` | `1.00` |
| `damage_mul` | `1.00` | `1.08` | `1.00` |
| `rof_cd_mul` | `1.00` | `0.93` | `1.00` |
| `headshot_bonus` | `+0.05` | `0.00` | `0.00` |

> **Design Note (`hp_mul` calibration):** Vanguard retains `hp_mul: 1.00` rather than `0.92` so baseline Trooper (`100 HP / 50 SHD` = `150 EHP`) preserves existing health-baseline tests while remaining tightly balanced against Dominion Trooper (`115 HP / 30 SHD` = `145 EHP`, `+16%` raw DPS from `1.08 / 0.93`, `+5%` sprint speed, slower shield recovery).

### AI Class Composition
- **Vanguard Coalition** (support/defense/precision): `30% Trooper`, `30% Marksman`, `20% Engineer`, `20% Heavy`.
- **Iron Dominion** (shock assault): `50% Trooper`, `30% Heavy`, `10% Marksman`, `10% Engineer`.
- **Bonus Elite AI Cap**: Up to `3` active elite bonus-class (`Jet` / `Infiltrator`) AI troopers per side (raised from `2`) once tickets dip below escalation threshold or player unlocks a bonus class.

## 2. Beefed-Up `MapSize`-Scaled Teams & Tickets
`roster_for_size(size: MapSize, is_indoor: bool) -> RosterConfig`:

| Pool | `Small` | `Medium` | `Large` |
|---|---:|---:|---:|
| Ground AI / side (outdoor / indoor) | `14` / `16` | `18` / `20` | `22` / `24` |
| Cruiser Marines / ship | `3` | `5` | `6` |
| AI Starfighters / side | `6` | `8` | `10` |
| Hover Tanks / side (outdoor) | `2` (`1 AI + 1 parked`) | `3` (`2 AI + 1 parked`) | `4` (`2 AI + 2 parked`) |
| Starting Tickets | `150` | `200` | `260` |

Indoor mode disables Hover Tanks (`0` per side). `parked_tank_spawn` places extra parked tanks on distinct unobstructed shoulder offsets around each home CP without overlapping prior tanks, pads, or structures. Extra AI tanks stagger along their faction's `tank_lanes` segments. All 6 Cruiser Marine slots and patrol paths sit inside unobstructed Hangar, Fore Spine, Fore Port Shield Chamber, Command Vault, and Aft Reactor corridors clear of `CRUISER_INTERIOR_WALLS`, `CRUISER_INTERIOR_COVER`, and `CRUISER_CORE_COLLIDERS`.

## 3. Playable Side Toggle & Dominion IFF Inversion
- `MapOverrides.player_faction: Option<Faction>` (default `None` -> `Faction::Vanguard`; `Neutral` sanitizes to `Vanguard`).
- `MapSpec.player_faction: Faction` preserves terrain determinism across side flips.
- CLI flag `--faction <vanguard|dominion>` (via `pico-args`, documented in `--help`).
- Live Title-screen `[F]` key-edge toggle (and Xbox `LB`) flips `Vanguard <-> Dominion` via `rebuild_map` while staying on `GamePhase::Title`.
- Playing as Dominion:
  - Spawns at Dominion's Home CP (or Dominion Indoor Hangar Bay in indoor mode), wearing Dominion armor, firing red bolts, and commanding Dominion AI.
  - Respawn map filters friendly CPs for `player_faction`, orbital hangar targets `IDS SOVEREIGN` (`flagship_index(Dominion) = 1`), and orbital preview camera orbits `IDS SOVEREIGN`.
  - Boarding alert triggers on enemy flagship (`VCS RESOLUTE` for Dominion, `IDS SOVEREIGN` for Vanguard).
  - Player deaths deduct from `player_faction`'s tickets; `Victory` occurs when `player_faction.enemy()` hits `0` tickets, `Defeat` when `player_faction` hits `0`.
  - Title header renders a faction pill (`SIDE: VANGUARD` / `SIDE: DOMINION`) and `[F] SIDE` hint.
  - HUD IFF chevrons, reticle color, target card (`[ALLY]` vs `[FOE]`), active capture bar, respawn map badges/markers/class-card HP+SHD stats, offscreen nearest-pad marker, cloaked-enemy filtering, `TICKET BLEED` alert, and Victory/Defeat banner invert cleanly for `hud.player_faction`.

## 4. Acceptance Criteria
1. `FactionProfile` asymmetry verified on Vanguard vs. Dominion troopers (HP, SHD, regen delay/rate, sprint speed, spread, cooling, damage, ROF cooldown, HS bonus).
2. `roster_for_size` verified across `Small`, `Medium`, and `Large` (ground AI, marines, fighters, tanks, starting tickets) with zero spawn overlaps and zero NaN.
3. All 6 Cruiser Marine spawn slots & patrol endpoints verified clear of interior walls, cover, and core colliders.
4. `--faction dominion` CLI flag, Title `[F]` toggle, Dominion home CP & `IDS SOVEREIGN` orbital spawn, friendly CP filtering, and Dominion Victory/Defeat inversion pass unit tests.
5. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`, and 120-frame M1 Pro Metal benchmark on `Large` `Mixed` pass.
6. Visual QA captures at `1920x1080`: `faction_title_toggle.png` and `dominion_playing_hud.png` inspected for crisp pure-ASCII HUD layout with zero overlaps.
