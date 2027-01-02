# PRD 063: Shared Touch-Friendly Map Config UI for Single-Player & Multiplayer

## 1. Objective

Provide Single-Player (`GamePhase::Title`) with an intuitive, touch- and mouse-friendly interactive map configuration UI for **all six map features** (`Mode`, `Size`, `Terrain/Layout`, `Biome`, `Weather`, `Seed`) plus **Switch Side**, visually consistent with **Multiplayer Between-Rounds Intermission** (PRD 053) and powered by **one shared layout, hit-testing, tile renderer, and config-cycling architecture**.

---

## 2. Shared Architecture

### 2.1 Shared Layout & Hit-Testing (`src/types.rs` -> `menu_layout`)

- `MapConfigField` (`#[repr(u8)]`): `Mode = 0`, `Size = 1`, `Terrain = 2`, `Biome = 3`, `Weather = 4`, `Seed = 5` (`COUNT = 6`, `ALL`).
- `MapConfigGrid`: holds `pub tiles: [UiRect; MapConfigField::COUNT]` with:
  - `MapConfigGrid::grid_2x3(x, y, col_w, row_h, gap_x, gap_y)` — 2×3 layout embedded by `IntermissionLayout`.
  - `MapConfigGrid::strip_1x6(x, y, total_w, row_h, gap_x)` — centered 1×6 horizontal strip embedded by `TitleLayout`.
  - Shared `rect(field)`, `hit_test(mp_logical) -> Option<MapConfigField>`, and `field_center_px(field, scale) -> Vec2`.
- `IntermissionLayout`: embeds `pub map_grid: MapConfigGrid` and delegates map-tile hit-testing directly to `self.map_grid.hit_test(mp_logical)`.
- `TitleButton` & `TitleLayout`:
  - `side_btn`: top-left tappable `SIDE: VANGUARD / DOMINION` button (`16, 14, 208×44`), symmetric with top-right `online_btn`.
  - `controls_btn`: top-left `[K] CONTROLS` button (`16, 94, 208×36`), strictly below `side_btn`, `[F] SWITCH SIDE` caption, and the centered Sector Summary Banner.
  - `online_btn`: top-right `[P] ONLINE` button (`vw - 224, 14, 208×44`).
  - `map_grid`: shared 1×6 `MapConfigGrid` centered inside the bottom glass bar (`y = vh - 166`, height `46 >= 44` logical px; tile width `193.7 >= 192` logical px at `1280×720` and `2400×1080`), leaving `y = 140..vh - 178` (`402` logical px) of completely unobstructed live 3D battlefield vista in the center AND clearing both the Android `PERF` pill and Web `#util-bar` (`FS` / `GFX`) cleanly.
  - `deploy_btn`: centered primary `[ENTER / CLICK] DEPLOY TO BATTLE` CTA (`420×46` at `y = vh - 108`).
  - Backward-compatible helpers `title_online_rect`, `hit_test_title_online`, `title_controls_rect`, and `hit_test_title_controls` delegate directly to `TitleLayout`.

### 2.2 Shared Renderer (`src/render/hud.rs`)

- `MapConfigView<'a>`, `draw_map_config_tile(...)`, and `draw_map_config_grid(b, &grid, &view, hovered_field)` render all 6 tiles with zero per-frame heap allocations and pure uppercase ASCII (`32..=95`).
- Automatically adapts tile text scale (`S12` on wide tiles `>= 168` logical px, `S11` on compact 4:3 tiles such as `800×600`) so the longest labels (`VERDANT HIGHLANDS`, `MESA ARCHIPELAGO`, `VOLCANIC ASHFALL`, `THREE-LANE DECK`) never clip or overlap the right-side chevron.
- Visually distinguishes **Open** (cyan accent + chevron + hover pulse), **Indoor Weather N/A** (muted glass, no chevron), and **Match Locked** (amber accent, no chevron).
- Both `draw_online_intermission_overlay` (`2×3` `layout.map_grid`, honoring `cfg.map_locked`) and `draw_title_overlay` (`1×6` `layout.map_grid`, `locked: false`) call the exact same `draw_map_config_grid` helper.
- `draw_title_overlay` replaces the static non-clickable amber hotkey line with the live `MapConfigGrid` strip and renders `side_btn`, `controls_btn`, `online_btn`, and `deploy_btn` via shared `draw_menu_button` with hover highlights.

### 2.3 Shared Cycling & Touch-Safe Title Interaction (`src/sim/mod.rs`)

- Pure `cycle_sp_map_config_field(...)` helper shared by both keyboard/gamepad shortcuts and mouse/touch clicks on `TitleLayout::hit_test`:
  - `Mode` -> cycles `Outdoor -> Mixed -> Indoor`
  - `Size` -> cycles `Small -> Medium -> Large`
  - `Terrain` -> cycles outdoor `MapArchetype` when outdoor/mixed, or `IndoorLayoutKind` when indoor
  - `Biome` -> cycles `BiomeId`
  - `Weather` -> cycles `WeatherKind` when outdoors (no-op in indoor mode)
  - `Seed` -> rolls a fresh deterministic seed while preserving mode, size, symmetry, and faction
- Clicking/tapping any active map tile or `SwitchSide` rebuilds the live 3D Title preview in-place (`GamePhase::Title`) and emits `SoundEvent::CaptureTick` + `HapticCue::UiSelect`.
- **Touch-Safe Miss Protection**: Clicking or tapping empty background space on `GamePhase::Title` does **not** accidentally deploy. Only clicking/tapping `TitleButton::Deploy` (or pressing `Enter` / `Space` / Gamepad `A`) enters `GamePhase::Playing`.
- Native Android (`TouchOverlayView.kt`) and Web (`web/touch.js`) already forward menu taps as pixel-accurate mouse move + button events in `!inGameplay`, so all 10 Title interactive controls work out of the box on touchscreens with zero platform-specific hacks.

---

## 3. Verification Gates

1. **Layout & Hit-Test Unit Tests (`src/types.rs`)**: Zero overlap and strict viewport bounds across `800×600`, `1280×720`, `1920×1080`, `2400×1080`, `2560×1440`, `2880×1800`, and `3024×1964` for both `TitleLayout` and `IntermissionLayout` sharing `MapConfigGrid`.
2. **HUD Glyph Bounds Tests (`src/render/hud.rs`)**: Verify every glyph inside `TitleLayout`'s 6 tiles stays strictly inside its tile bounds with the longest biome/terrain/weather/layout names across `800×600`, `1280×720`, `2400×1080`, and `2560×1440`.
3. **Simulation Interaction Tests (`src/sim/mod.rs`)**: Verify clicking each of the 6 `MapConfigField` tiles (outdoor & indoor), `SwitchSide`, empty background space (no accidental deploy), and `Deploy` behaves deterministically with `map_generation_rev` increments, UI audio, and `UiSelect` haptics.
4. **Visual & Device QA**:
   - Inspect macOS headless renders (`1280×720`) of Single-Player Title and Multiplayer Intermission for visual consistency.
   - Build Android APK, run on arm64 `medium_phone` (`2400×1080`) emulator, capture Title before and after live `adb shell input tap` hits on `BIOME`, `MODE`, and `SIDE`, and verify zero overlap with the bottom-right `PERF` pill.
5. **Repo Guardrails**: Zero new crates, `0` `objc_msgSend`, `0` `flt2dec`, empty `protocol.rs` diff, macOS release binary `< 1152 KiB`, `22/22` Android JNI symbols, and full green CI.
