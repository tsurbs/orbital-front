# PRD 030: Main Menu Navigation (Pause + Between Games) & Fresh CP-Anchored AI Match Start

## 1. Motivation & Problem Statement
Players previously had no way to return to the Start Menu (`GamePhase::Title`) once a match began — neither from the Pause overlay (`GamePhase::Paused`) nor from the post-match Victory/Defeat screen (`GamePhase::Victory | GamePhase::Defeat`) — preventing them from changing map mode (`[D]`), map size (`[S]`), terrain (`[M]`), indoor layout (`[L]`), seed (`[N]`), biome (`[B]`), or weather (`[W]`) without quitting the binary. In addition, the Pause and End-of-Match overlays lacked clickable holographic buttons with shared Retina hit-testing, and deploying from the Title screen simply flipped `game_phase` to `Playing` while leaving AI troopers scattered mid-field from the Title background battle (and initial `World::from_map` placement spawned outdoor troopers mid-field and indoor troopers at neutral CPs instead of around each faction's owned Command Posts).

PRD 030 introduces clean keyboard + clickable holographic Main Menu navigation from both Pause and Victory/Defeat screens, and guarantees a crisp, fair match start where all ground AI troopers deploy freshly from their faction's owned starting Command Posts at the exact moment the player enters battle.

## 2. Core Design & Architectural Specification

### 2.1 Return to Start Menu (`Simulation::return_to_title`)
- Add `pub fn return_to_title(&mut self)` on `Simulation` (`src/sim/mod.rs`):
  - Rebuilds cleanly into `GamePhase::Title` via `self.rebuild_map(self.world.seed, self.map_overrides, GamePhase::Title)`, preserving the player's current map seed, map overrides (mode, size, biome, terrain archetype, indoor layout, weather, symmetry, CP count), look sensitivity (`sens_step` / `look_sensitivity`), flight pitch invert (`invert_flight_pitch`), and telemetry toggle (`show_telemetry`).
  - Resets `map_expanded = false`, `selected_spawn_cp = 0`, `hovered_spawn_id = None`, `hovered_menu_btn = None`, `interact_prompt = None`, combat/control alerts, tickets (`150` vs `150`), and score.
  - Unlocks the cursor automatically (`game_phase != GamePhase::Playing`) and mutes continuous combat/engine audio cleanly as `GamePhase::Title` expects.

### 2.2 Pause Menu (`GamePhase::Paused`) Navigation & Clickable Buttons
- **Shared Retina-Safe Layout (`src/types.rs::menu_layout::PauseMenuLayout`)**:
  - Pure-math 720p logical layout (`620 x 274` centered card) shared 1:1 between `src/sim/mod.rs` (hit-testing) and `src/render/hud.rs` (rendering) via `from_screen` / `from_logical`, matching `respawn_layout` scaling (`s = clamp(height / 720.0, 0.75, 2.5)`).
  - Three stacked clickable holographic buttons (`PauseButton::Resume`, `PauseButton::Restart`, `PauseButton::MainMenu`) with live hover highlight (`HudState::hovered_menu_btn`):
    - **`[ESC / P] RESUME`** — resumes `GamePhase::Playing` cleanly with `0.15 s` primary fire guard + held-LMB suppression so clicking Resume never fires a stray shot.
    - **`[R] RESTART MATCH`** — calls `self.reset_match()` cleanly (with click fire guard when triggered by mouse).
    - **`[M] MAIN MENU`** — calls `self.return_to_title()`.
  - Keyboard shortcuts `[Esc]` / `[P]` / `[Enter]` (Resume), `[R]` (Restart Match), and `[M]` (Main Menu) all work alongside clicking the corresponding button; clicking outside buttons does not accidentally unpause or trigger actions.

### 2.3 End-of-Match (`GamePhase::Victory | GamePhase::Defeat`) Navigation & Clickable Buttons
- **Shared Retina-Safe Layout (`src/types.rs::menu_layout::EndgameLayout`)**:
  - Full-width centered dark-glass end-of-match banner (`240.0` logical px tall) with two crisp side-by-side clickable holographic action buttons (`EndgameButton::Rematch`, `EndgameButton::MainMenu`) and live hover highlight:
    - **`[ENTER / R] REMATCH`** — starts a fresh rematch (`self.reset_match()`, with click fire guard when triggered by mouse).
    - **`[M / ESC] MAIN MENU`** — calls `self.return_to_title()`.
  - Keyboard shortcuts `[Enter]` / `[R]` (Rematch) and `[M]` / `[Esc]` (Main Menu) work alongside button clicks.
  - Cursor remains unlocked during `GamePhase::Victory | GamePhase::Defeat` (`game_phase != GamePhase::Playing`) so the player can effortlessly click either button.

### 2.4 Fresh CP-Anchored AI Match Start (`src/world/mod.rs`, `src/sim/mod.rs`)
- **Initial Ground AI Placement (`World::populate_initial_units` & `World::initial_cp_spawn_point`)**:
  - Every initial ground AI trooper (excluding orbital Cruiser Marine Defenders with `cruiser_home.is_some()`) is assigned strictly round-robin across its faction's **owned starting Command Posts** (`spawn_cp = owned_cps[i % owned_n]`) — never mid-field and never at neutral Command Posts.
  - `initial_cp_spawn_point` evaluates collision-free, walkable concentric ring slots (`~5.0..13.5 m` from the CP pad, guaranteed `<= 16.0 m`), respecting indoor floor bounds, parked hangar starfighter clearance, outdoor slope & liquid checks, structure/natural-obstacle clearance, and trooper spacing.
  - Existing mid-match `safe_spawn_point_for_cp` enemy-camper-aware respawn rings remain untouched.
- **Fresh Match Reset on `Title -> Playing` (`src/sim/mod.rs`)**:
  - While on `GamePhase::Title`, the live animated background battle continues running as before.
  - The instant the player deploys (`[Enter]`, `[Space]`, or click on Title), `Simulation::step` rebuilds the match cleanly via `self.rebuild_map(self.world.seed, self.map_overrides, GamePhase::Playing)` — preserving the **exact** previewed `seed` and `map_overrides` (mode, size, biome, terrain, indoor layout, weather), resetting tickets to `150` vs `150`, `player_score = 0`, all Command Posts to starting ownership, and spawning all allied and enemy ground AI troopers freshly around their owned starting Command Posts at the exact moment the player enters battle.

## 3. Guardrails & Acceptance Criteria
1. **Guardrails**: Zero external crates, zero `core::num::flt2dec`, pure uppercase ASCII HUD (`32..=95`), zero per-frame hot-loop heap allocations, no edits to `src/ai/` or `src/physics/`, release binary `<= 760 KiB`.
2. **Pause Menu Navigation**: `[M]` hotkey and mouse click on `MAIN MENU` transition `Paused -> Title` cleanly while preserving sensitivity, pitch invert, telemetry toggle, seed, and map overrides, and resetting `map_expanded`; `RESUME` click preserves stray-shot fire guard; `RESTART MATCH` click resets match cleanly.
3. **End-of-Match Navigation**: `[M]` / `[Esc]` hotkeys and clicking `MAIN MENU` transition `Victory` and `Defeat` back to `Title`; `[Enter]` / `[R]` and clicking `REMATCH` start a fresh rematch; hover state highlights the hovered button accurately across standard and Retina resolutions.
4. **Fresh CP-Anchored Match Start**: Advancing `GamePhase::Title` for `10+` seconds (so preview AI march away and fight) and then deploying (`Title -> Playing`) preserves the exact `seed` and `map_overrides`, resets tickets to `150/150` and `player_score = 0`, restores all starting CP ownership, and places every alive ground AI trooper within `16 m` of one of its faction's owned starting Command Posts with zero structure overlap (verified across both Outdoor/Mixed and IndoorBase maps).
5. **Visual Verification**: High-res Metal PNG captures of the updated Pause Menu (`RESUME` / `RESTART MATCH` / `MAIN MENU`) and Victory/Defeat End Screen (`REMATCH` / `MAIN MENU`) show zero text overlap, crisp holographic button borders, and clean hover styling.
