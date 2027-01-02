# PRD 067 — Code-Size Reorganization & Deduplication: `src/render/hud/` & `src/types/`

## 1. Goal & Motivation

Prior to PRD 067, two core UI and data-model monoliths accounted for **14,166 lines** across just two files:
- `src/render/hud.rs`: **10,364 LOC** (7,307 implementation + 3,057 unit tests)
- `src/types.rs`: **3,802 LOC** (3,059 implementation + 743 unit tests)

PRD 067 decomposes both monoliths into focused, navigable directory modules while actively eliminating duplicated widget drawing, hit-testing boilerplate, screen-scaling math, and repetitive test scaffolding — preserving:
- **100% pixel-identical HUD rendering** across all game phases and resolutions (verified bit-for-bit across all 7 headless Metal capture PNGs).
- **100% external API compatibility** (`crate::render::hud::*` and `crate::types::*` unchanged; `src/render/mod.rs` and `src/lib.rs` untouched).
- **Zero per-frame heap allocations**, pure uppercase ASCII (`32..=95`), `0` `flt2dec` symbols, `0` `objc_msgSend`, `0` new crates, and `<= 1,105 KiB` macOS release binary.

---

## 2. Module Trees

### 2.1 `src/render/hud/` (replaces `src/render/hud.rs`)

| File | Responsibility | LOC |
|---|---|---:|
| `src/render/hud/mod.rs` | Thin top-level `build_hud_quads` dispatch, final uniform device-pixel scale pass, and `HudQuad` / `HUD_MODE_*` re-exports. | 131 |
| `src/render/hud/widgets.rs` | Palette & constants, `HudQuad`, `Op` static shape bytecode, `StrBuf` (`push_str`, `push_sep`, `push_int`, `push_fixed_ascii`, `push_room_code`), `fmt_fixed_bytes`, `HudBuilder` primitives (`box_ui`, `box_rect`, `rbox_rect`, `rect_ui`, `dual_line`, `chip_str`, `outlined_bar`, `flank_arc`, `bar`, `pill`, `feed_card`), `mode_str` / `gp_str` / `push_touch_clean_alert`, `BtnTheme` + `BTN_*` themes, `draw_modal_frame`, `draw_menu_button`, `draw_faction_button`, and shared `draw_map_config_tile` / `draw_map_config_grid`. | 1,483 |
| `src/render/hud/menus.rs` | Interactive modal & overlay screens: Title, Pause, Controls & Bindings (with shared `draw_tuning_card`, `draw_stepper_pair`, `draw_stepper_val_chip`), Online Pause, shared `draw_mp_roster_panel`, Online Lobby, Death Attribution card, Respawn/Redeployment, Online Between-Rounds Intermission, and Victory/Defeat. | 2,180 |
| `src/render/hud/tactical.rs` | In-combat tactical HUD: 360° compass tape, top Conquest & cruiser status bar, 5-band altitude ribbon, world CP/IFF/subsystem markers, floating multiplayer nametags & online badge, center avionics (starfighter horizon/pitch-ladder/FPM/arcs, hover tank & infantry reticles, Marksman 3.0× optical scope), target card, active CP capture widget, combat alerts, off-screen chevrons, score popups, bottom-right status cluster (with shared `draw_shield_strip`), kill feed, and telemetry card. | 2,291 |
| `src/render/hud/radar.rs` | Corner circular minimap (analytic circle-clipped floorplan rooms, cruiser interiors, outdoor buildings, landing pads, live blast doors, CPs, radar sweep, pad cue) and shared north-up `draw_tactical_map_contents` + `draw_expanded_map`. | 743 |
| `src/render/hud/tests.rs` | All 30 HUD unit tests with shared builders and geometry assertions (`build_at`, `assert_quads_finite`, `count_glyphs_in`, `assert_modal_glyphs_fit`, `assert_no_overlaps`, `make_cp_set`, `sample_mp_roster`, `fp_rect`, `bdoor`, `mbox`, `map_dot`, `tgt_info`). | 2,300 |
| **Subtotal `src/render/hud/`** | | **9,128** |

### 2.2 `src/types/` (replaces `src/types.rs`)

| File | Responsibility | LOC |
|---|---|---:|
| `src/types/mod.rs` | Core game enums & scene/audio structs (`ORBITAL_SPAWN_ID`, `Faction`, `InfantryClass`, `WeaponVariant`, `AwardTier`, `AltitudeRegime`, `GamePhase`, `MeshId`, `Vertex`, `MeshData`, `RenderInstance`, `PointLight`, `SubsystemKind`, `SceneSnapshot`, `SoundEvent`, `AudioCue`, `EngineAudioState`, `CaptureShot`) + `pub use` re-exports of all submodules. | 619 |
| `src/types/ui_layout.rs` | `respawn_layout` (`UiRect`, `RespawnLayout`) and `menu_layout` (`PauseMenuLayout`, `EndgameLayout`, `MapConfigField`, `MapConfigGrid`, `TitleLayout`, `ControlsLayout`, `LobbyLayout`, `OnlinePauseLayout`, `IntermissionLayout`) backed by shared `screen_metrics`, `to_logical_px`, `hit_test_slice`, `hit_test_index`, `grid_2x3_rects`, `MapConfigField::from_offset`, `UiRect::center_px` / `UiRect::overlaps`, and `impl_screen_layout!`. | 1,016 |
| `src/types/input.rs` | `Key`, `InputState`, touch/gamepad/hardware-keyboard state machine, deduplicated edge-trigger helper (`set_button_edge`) and keyboard look axis helper. | 423 |
| `src/types/hud_state.rs` | `HudState`, `CommandPostHud`, `SubsystemHud`, `CapitalShipHud`, `KillFeedEntry`, `RadarBlip`, `RespawnMapDot`, `FloorplanRect`, `BlastDoorHud`, `MinimapBox`, `TelemetrySnapshot`, `ActiveCaptureHud`, `DamageIndicator`, `TargetInfoHud`, `IffMarker`, `OffscreenMarker`, `CombatAlert`, `ScorePopup`, `RemoteNametag`, `MpRosterRow`, `MpRoomConfig`, `LobbyRoomRow`, `LobbyHudState`, and `DeathAttribution` (with shared `str_slices_to_bytes`). | 885 |
| `src/types/tests.rs` | All 11 layout, input, and type unit tests using shared resolution matrices and overlap/containment assertion helpers. | 600 |
| **Subtotal `src/types/`** | | **3,543** |

---

## 3. Key Deduplications

1. **Button Themes & Rect Helpers (`widgets.rs`, `menus.rs`)**: Consolidated 30+ 9-argument `draw_menu_button` calls onto 6-argument `BtnTheme` constants (`BTN_PRIMARY`, `BTN_CTRL`, `BTN_GREEN`, `BTN_MUTED`, `BTN_AMBER`, `BTN_DANGER`, `BTN_BACK`, `BTN_STEP`, `BTN_DOM`, `BTN_VAN`), `draw_faction_button`, `switch_side_label`, `draw_modal_frame`, `b.box_rect` / `b.rbox_rect` / `b.rect_ui`, and `b.chip_str`.
2. **Controls Tuning Cards & Scope/Shield Helpers (`menus.rs`, `tactical.rs`)**: Factored `draw_tuning_card`, `draw_stepper_pair`, `draw_stepper_val_chip`, `b.dual_line` (for the Marksman scope stadia/reticle ticks), `b.outlined_bar` (for IFF & remote nametag HP bars), `draw_shield_strip` (`R-SHD` / `DOME`), and `StrBuf::{push_str, push_sep, push_int, push_fixed_ascii, push_room_code}`.
3. **Layout Math & Hit-Testing (`ui_layout.rs`)**: Eliminated duplicated `screen_metrics`, `to_logical`, `2x3` grid construction (`grid_2x3_rects`), `MapConfigField::from_offset`, and long `if/else if` hit-test chains via `hit_test_slice`, `hit_test_index`, and `impl_screen_layout!`.
4. **Input Edge Triggering & Death Attribution (`input.rs`, `hud_state.rs`)**: Unified key/mouse button edge transitions via `set_button_edge` and byte-slice conversion via `str_slices_to_bytes`.
5. **Test Scaffolding (`hud/tests.rs`, `types/tests.rs`)**: Factored shared resolution tables, `build_at`, `assert_quads_finite`, `assert_modal_glyphs_fit`, `count_glyphs_in`, `assert_no_overlaps`, `assert_contained_in`, and compact HUD fixture builders with zero loss of test count or assertion coverage.

---

## 4. BEFORE → AFTER Metrics

### 4.1 Source Line Counts (`wc -l`)

| Area | BEFORE | AFTER | Delta |
|---|---:|---:|---:|
| `src/render/hud.rs` → `src/render/hud/*.rs` | 10,364 | 9,128 | **-1,236 (-11.9%)** |
| `src/types.rs` → `src/types/*.rs` | 3,802 | 3,543 | **-259 (-6.8%)** |
| **Combined Total** | **14,166** | **12,671** | **-1,495 (-10.6%)** |

### 4.2 Release Artifact Sizes

| Artifact | BEFORE Raw | AFTER Raw | Delta Raw | BEFORE Gzip | AFTER Gzip | Delta Gzip |
|---|---:|---:|---:|---:|---:|---:|
| macOS release binary (`target/release/orbital-front`) | 1,131,584 B (1,105.06 KiB) | 1,131,584 B (1,105.06 KiB) | 0 B (`<= 1,105 KiB`) | 676,192 B (660.34 KiB) | 675,843 B (660.00 KiB) | **-349 B** |
| WASM cdylib (`orbital_front_web.wasm`) | 1,086,898 B (1,061.42 KiB) | 1,085,731 B (1,060.28 KiB) | **-1,167 B (-1.14 KiB)** | 420,252 B (410.40 KiB) | 420,218 B (410.37 KiB) | **-34 B** |
| Android cdylib (`liborbital_front_android.so`) | 1,583,968 B (1,546.84 KiB) | 1,583,504 B (1,546.39 KiB) | **-464 B** | 866,304 B (846.00 KiB) | 866,840 B (846.52 KiB) | +536 B |

### 4.3 Verification & Guardrails

- **Formatting & Clippy**: `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` pass with zero warnings across root, `server/`, `web/wasm/` (`wasm32-unknown-unknown` + `simd128`), and `android/rust/` (`aarch64-linux-android`).
- **Tests**: All **334** root lib tests (11 ignored) + **1** bin test + **15** server tests pass (test count identical to baseline: 30 HUD tests + 11 types tests).
- **Visual Parity**: All 7 headless macOS Metal `--capture-dir` PNGs (`01_title_overview.png` through `07_telemetry_and_hud.png`) verified **100% byte-identical** (`diff -rq` exit 0) against pre-refactor captures, plus visual inspection of Title, Infantry Combat, and Starfighter/Telemetry frames.
- **Guardrails**: `0` new crates, `0` raw `objc_msgSend`, `0` exported `flt2dec` symbols, empty `diff -u src/net/protocol.rs server/src/protocol.rs`, macOS release binary `<= 1,105 KiB` (`< 1,152 KiB`).
