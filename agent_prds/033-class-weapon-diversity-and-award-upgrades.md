# PRD 033 — Modern Multi-Dimensional Class Weapon Arsenal (12 Primaries) & Live In-Match `MK I -> MK II -> MK III ELITE` Award Upgrades

## 1. Overview & Motivation

Previously, all six infantry classes shared a single primary blaster with mostly linear fire-rate and damage differences. To elevate infantry gunplay into a deeply tactical, modern combined-arms sandbox (while preserving classic Battlefront II live match progression), this PRD introduces:

1. **12 Distinct Primary Weapons (2 per Infantry Class)** engineered across **7 orthogonal weapon diversity dimensions** so every primary feels, sounds, and plays unmistakably differently across open canyons, Indoor Base blast-door corridors, and Capital Cruiser boarding decks.
2. **Live In-Match `MK I -> MK II -> MK III ELITE` Award Progression** tracking per-class match mastery points (`class_mastery: [u32; 6]`), automatically upgrading the player's weapon in real time at `250 PTS` (`MK II VETERAN`) and `600 PTS` (`MK III ELITE AWARD`) with a one-shot golden combat alert, celebratory audio chime, superheated gold/cyan tracers, pitched audio bite, and each weapon's signature `MK III` mechanical perk.
3. **Compact 2-Primary Loadout Selector** on the Redeployment screen (`[R]` hotkey + shared Retina click hit-testing) and live friendly Command Post / Hangar swapping (`[R]` when weapon heat is cool), plus a clean HUD weapon name + `MK I / MK II / MK III` badge and reticle Spool/Charge arc.
4. **AI Loadout Diversity** so allied and enemy squads spawn with a deterministic mix of Primary A and Primary B weapons (e.g., Dominion Heavies banking Plasma Mortars down indoor corridors and Engineers wielding true 7-pellet Arc Scatterguns).

---

## 2. The 7 Modern Weapon Diversity Dimensions

Every primary weapon is defined declaratively in `src/sim/weapons.rs` (`WEAPON_SPECS: [WeaponSpec; 12]`) across seven orthogonal axes:

| # | Dimension | Mechanics & Parameters |
|---|---|---|
| **1** | **Trigger / Cadence** | `Auto`, `AdsBurst3` (full-auto hip-fire, tight 3-round burst when ADS), `Burst3` (3-round burst, 4-round at `MK III`), `SpoolRotary` (`0.42 s` barrel spool-up into `~14.5 rps`), `ChargeRail` (tap scout shot or hold ADS `0 -> 1.0 s` for piercing rail beam), `ScatterPellet` (7-pellet conical blast), `ArcMortar` (ballistic shell), `TwinAlternating` (alternating left/right muzzles), `SemiAuto` (crisp rhythmic battle rifle / hand-cannon). |
| **2** | **Projectile Physics** | Muzzle velocity (`46 m/s` mortar to `680 m/s` charged rail), gravity (`16 m/s^2` plasma mortar arc), wall/floor bounce (`1` bank for Plasma Mortar & `MK III` Scattergun Ricochet Flechettes), multi-target corridor piercing (`3` aligned enemies for charged Rail Beam), and conical 7-pellet scatter geometry. |
| **3** | **Armor / Shield Affinity** | Dedicated multipliers against personal shields (`shield_mul`), Hover Tanks & Starfighters (`armor_mul`), and Capital Cruiser external/internal Subsystems (`subsystem_mul`), plus `MK III` Disruptor Pistol ambush-headshot personal shield bypass. |
| **4** | **Range Falloff** | Piecewise-linear damage curve `[falloff_start_m, falloff_end_m] -> falloff_min_mul`: CQC weapons drop sharply at range (`Arc Scattergun` past `26 m`, `Breacher Carbine` past `42 m`), while precision rifles hold lethality downrange. |
| **5** | **Handling / Mobility** | Active firing/spooled movement speed multiplier (`0.75x` on `Rotary Chaingun`), hip vs ADS spread, zero airborne spread bloom on Jet primaries (`Twin Pulse Blasters` & `Arc-Burst Carbine`), recoil kick, bloom, and heat/cooling curves. |
| **6** | **Tactical Status Hooks** | EMP shield-regen stall (`emp_stall_sec` extending target `shield_regen_delay`), stealth suppressed fire (does **not** ping enemy radar or alert distant AI), Optical Camo cloak-break ambush multiplier (`1.35x`), and signature `MK III` on-hit/on-kill mechanical perks. |
| **7** | **Live `MK I -> MK II -> MK III` Award Progression** | Per-class match mastery (`0+` / `250+` / `600+` PTS) granting stat refinement at `MK II` and superheated visuals, crisp audio pitch lift, and signature gameplay perks at `MK III`. |

---

## 3. Complete 12-Weapon Roster (2 Primaries per Class)

| Class | Slot | Weapon Name | Fire Behavior | Core Identity & Multipliers | `MK III` ELITE Mechanical Perk |
|---|---|---|---|---|---|
| **Trooper** | **A** | `PULSE RIFLE` | `AdsBurst3` | Auto hip-fire, tight 3-rd precision burst when ADS (`Z`/`RMB`); `1.45x` HS; balanced mid-range. | Superheated `+22%` bolt velocity + `2.2 m` impact spark splash. |
| **Trooper** | **B** | `BREACHER CARBINE` | `Auto` | High-ROF CQC auto; `+30%` vs shields; steep range falloff past `42 m`. | **RAPID VENT**: kills instantly vent `35%` weapon heat. |
| **Heavy** | **A** | `ROTARY CHAINGUN` | `SpoolRotary` | `0.42 s` spool-up (rising servo cue + reticle spool arc) into `~14.5 rps`; `0.75x` move speed while spooled/firing; `+25%` vs shields & vehicles. | Faster `0.25 s` spool + fiery gold tracers + `+15%` anti-armor. |
| **Heavy** | **B** | `PLASMA MORTAR` | `ArcMortar` | Gravity-arced (`16 m/s^2`) glowing plasma shell; bounces once off walls/floors; `4.5 m` splash (`+35%` vs tanks/subsystems). | Wider `5.8 m` splash + `16%` faster cycle rate. |
| **Marksman** | **A** | `CHARGE RAIL RIFLE` | `ChargeRail` | Tap for scout shot OR hold ADS (`Z`/`RMB`) `0 -> 1.0 s` (reticle charge arc) for `680 m/s` Rail Beam piercing up to `3` aligned enemies; `1.80x` HS. | `35%` faster charge (`0.65 s`) + golden-cyan overcharged beam. |
| **Marksman** | **B** | `MARKSMAN DMR` | `SemiAuto` | Crisp semi-auto rapid battle rifle (`0.24 s` CD, zero charge delay); `1.65x` HS. | Hits apply EMP shield-regen stall (`+2.0 s`). |
| **Engineer** | **A** | `ARC SCATTERGUN` | `ScatterPellet` | True 7-pellet CQC shotgun (1 center + 6 hexagonal cone); steep falloff past `26 m`; punchy scatter synth cue. | **RICOCHET FLECHETTES**: pellets ricochet once off solid walls/floors around indoor corners. |
| **Engineer** | **B** | `ION DISRUPTOR SMG` | `Auto` | Rapid anti-shield / anti-armor ion bolts (`+45%` vs personal shields, Hover Tanks & Cruiser Shields/Cores). | **EMP ARC**: hits stall enemy shield regen for `2.5 s`. |
| **Jet** (`400 PTS`) | **A** | `TWIN PULSE BLASTERS` | `TwinAlternating` | Alternating left/right twin muzzle bolts; **zero airborne spread bloom**. | **AERIAL SURGE**: kills immediately restore `+35%` `jet_fuel`. |
| **Jet** (`400 PTS`) | **B** | `ARC-BURST CARBINE` | `Burst3` | Tight airborne 3-round EMP bursts (`+25%` vs shields, `1.8 s` EMP shield-regen stall, zero airborne bloom). | **4-ROUND OVERLOAD**: fires 4-round EMP bursts. |
| **Infiltrator** (`750 PTS`) | **A** | `SUPPRESSED SMG` | `Auto` | Whisper-quiet high-ROF stealth (no radar ping / no distant AI alert); `1.55x` HS + `1.35x` cloak-break ambush. | **PHANTOM RESET**: ambush kills refund `50%` Optical Camo cooldown. |
| **Infiltrator** (`750 PTS`) | **B** | `DISRUPTOR PISTOL` | `SemiAuto` | Suppressed high-caliber semi-auto hand-cannon; `1.85x` HS; `+40%` vs Hover Tanks & Cruiser Cores; `1.35x` ambush. | Ambush headshots bypass personal shields directly to HP. |

---

## 4. Live In-Match `MK I -> MK II -> MK III ELITE` Award Progression

- Stored on `Simulation` as `pub class_mastery: [u32; 6]` (indexed by `InfantryClass as usize`).
- Any positive score earned by the player while playing class `C` (kills, headshots, vehicles, subsystems, CP captures, hijacks, core repairs) increments `class_mastery[C]`.
- Mastery persists across deaths during the match and resets to `[0; 6]` on `reset_match()` / `rebuild_map()`.
- Tier thresholds:
  - **`MK I`**: `0..250` PTS — base weapon specification.
  - **`MK II` (VETERAN)**: `250..600` PTS — `+8%` damage, `0.85x` spread, `1.12x` cooling rate, `0.88x` spool/charge duration.
  - **`MK III` (ELITE AWARD)**: `600+` PTS — `+12%` damage, brighter superheated gold/cyan bolt visuals (higher HDR emissive & point light radius), `+12%` crisper audio pitch bite, AND the weapon's signature `MK III` mechanical perk.
- Crossing `250` or `600` triggers a one-shot golden `CombatAlert` (`AlertSeverity::Award`) displaying `WEAPON UPGRADED // MK II <WEAPON>` or `ELITE AWARD // MK III <WEAPON>` alongside a celebratory pitched UI chime.

---

## 5. Redeployment Loadout Selector & HUD UX

- **Per-class selection**: `selected_weapon_variant: [WeaponVariant; 6]` on `Simulation` persists per class throughout the match.
- **Redeployment Screen (`GamePhase::Respawn`)**:
  - Compact clickable **Primary Loadout Strip** (`weapon_strip`, `weapon_btn_a`, `weapon_btn_b` in `RespawnLayout`) directly between the `2x3` class grid and `[DEPLOY]` button: displays `PRIMARY [R]` with both weapon short names side-by-side; clicking either half or pressing `[R]` toggles between Primary A and Primary B with zero overlap across `1280x720`, `1920x1080`, `2560x1440`, and `3024x1964`.
- **In-Match Swapping**:
  - Pressing `[R]` while on foot inside a friendly Command Post or Cruiser Hangar (when `weapon_heat <= 0.25` and not overheated) swaps between Primary A and Primary B live with a brief confirmation alert.
- **Playing HUD**:
  - Bottom-right status card displays the active weapon short name alongside a crisp `MK I` / `MK II` / `MK III` badge (highlighted in gold at `MK III`).
  - Reticle renders a compact **Spool / Charge arc** around the crosshair whenever spooling the `Rotary Chaingun` (amber-orange fill) or charging the `Charge Rail Rifle` (cyan-to-gold fill).
  - Strictly pure uppercase ASCII (`32..=95`), zero `core::num::flt2dec`, zero new Metal shaders, zero per-frame hot-loop heap allocations.

---

## 6. Binary Size & Engineering Guardrails

- Zero external crates; zero `core::num::flt2dec`.
- Single `const WEAPON_SPECS: [WeaponSpec; 12]` table in `src/sim/weapons.rs`; runtime projectile attributes packed into a compact `ProjectileKind::WeaponShot` variant (`6` bytes) so existing `Projectile` literals stay untouched and binary size stays comfortably within the `760 KiB` CI gate (`778,240` bytes; if combined multi-PR integration ever requires a slight bump, cap minimally at `800 KiB`).

---

## 7. Acceptance Criteria

1. All 12 weapon specs pass validity tests (finite stats, distinct mechanics, pure uppercase ASCII `32..=95` names & alert strings).
2. Mechanical unit & integration tests pass for every signature behavior:
   - Rotary Chaingun `0.42 s` spool-up (`0.25 s` at `MK III`) + `0.75x` move slow + anti-shield/armor bonus.
   - Plasma Mortar `16 m/s^2` gravity arc + single wall/floor bounce + `4.5 m` (`5.8 m` `MK III`) splash.
   - Charge Rail Rifle tap vs `0 -> 1.0 s` (`0.65 s` `MK III`) ADS charge + piercing up to `3` aligned corridor enemies.
   - Marksman DMR `0.24 s` semi-auto + `1.65x` HS + `MK III` `2.0 s` EMP stall.
   - Arc Scattergun 7-pellet cone + falloff past `26 m` + `MK III` wall ricochet flechettes.
   - Ion Disruptor SMG `+45%` shield/tank/cruiser damage + `MK III` `2.5 s` EMP shield-regen stall.
   - Twin Pulse Blasters alternating muzzles + zero airborne spread bloom + `MK III` `+35%` `jet_fuel` on kill.
   - Arc-Burst Carbine 3-round EMP bursts (`4`-round at `MK III`).
   - Suppressed SMG stealth (no loud-fire radar/AI alert) + `1.35x` ambush + `MK III` `50%` cloak cooldown refund on ambush kill.
   - Disruptor Pistol `1.85x` HS + `+40%` vs tanks/cores + `MK III` ambush headshot shield bypass.
   - Pulse Rifle auto hip-fire / ADS 3-round burst + `MK III` `2.2 m` spark splash; Breacher Carbine `+30%` shield / `42 m` falloff + `MK III` `35%` kill heat vent.
3. Mastery progression `249 -> 250` (`MK II`) and `599 -> 600` (`MK III`) triggers one-shot golden alerts + audio chimes, persists across death, and resets on `reset_match()`.
4. Redeployment `[R]` hotkey + click hit-testing and Playing HUD `MK I/II/III` badge + spool/charge arc pass tests and visual Metal PNG inspection.
5. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo build --release` (within binary size cap) all pass cleanly.
