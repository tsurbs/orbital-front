# PRD 066 — Stage 3 Track B: Decompose & Shrink `src/sim/mod.rs`

## Objective
Decompose the `23,099`-line `src/sim/mod.rs` monolith into clean, cohesive submodules inside `src/sim/`, actively shrink total `src/sim/` source size via genuine boilerplate deduplication (without dropping any test coverage, assertions, or features), keep 100% of external `crate::sim` public exports unchanged, and preserve hot-loop performance and release binary size budgets across macOS, WASM, and Android.

## Architecture & Module Map (`src/sim/`)

| Module | LOC | Responsibility |
|---|---:|---|
| `src/sim/mod.rs` | 1,578 | `Simulation` struct definition, construction (`new`, `new_with_overrides`, `reset_match`, `rebuild_map`), top-level `step()` dispatcher, multiplayer network sync, parked vehicle respawn ticks, audio/haptics queues, and unchanged `pub` re-exports (`CameraOverride`, `spatialize_cue`, `hit_confirm_pitch`, `DamageSource`, `INITIAL_TICKETS`, `DAMAGE_INDICATOR_DURATION`, `SCORE_POPUP_DURATION`, and all existing `pub mod`s). |
| `src/sim/camera.rs` | 530 | `CameraRig`, `CameraOverride` (with `cinematic()` helper), spring-damped third-person/first-person/ADS/Marksman 3.0× optical scope/hover-tank/starfighter/respawn-preview/title-orbit camera math, wall pull-in, terrain clearance, recoil/shake, and audio `listener_frame`. |
| `src/sim/menus.rs` | 900 | All menu & overlay state machines and mouse/keyboard/gamepad handlers: Title (`step_title_menu`, `cycle_sp_map_config_field`), Controls (`open_controls_overlay`, `step_controls_overlay`, `apply_controls_tuning_row`), Solo/Online Pause (`step_pause_menu`), Multiplayer Lobby (`step_lobby_menu`), Solo Endgame / Online Intermission (`step_endgame_menu`), and Respawn (`step_respawn_menu`), sharing deduplicated `ui_feedback`, `toggle_haptics`, `resume_playing`, `host_lobby_room`, and `lcg_next_seed` helpers. |
| `src/sim/player.rs` | 1,267 | Player infantry movement, crouch/sprint/stamina, jump/jetpack, dodge roll / mid-air jet-dash, weapon heat/cooldown/spool/charge/firing, secondary ordnance (`fire_player_secondary`), vehicle boarding & hijack recording (`finish_vehicle_board`, `record_vehicle_hijack`), hazard damage (`apply_infantry_hazard_damage`), class unlocks/mastery/weapon variants (`try_select_class`, `cycle_unlocked_class`, `apply_live_class_if_on_foot`). |
| `src/sim/scene_emit.rs` | 2,218 | 3D scene & entity render-instance emission: `build_snapshot`, `build_snapshot_with_override`, grass pushers, foliage/prop culling (`emit_culled_opaque`), troopers (`emit_trooper_instances`), hover tanks (`emit_hover_tank_instances`), capital cruiser hulls/turrets/plumes/interiors (`emit_cruiser_turret_instances`, `emit_cruiser_engine_plumes`, `emit_cruiser_interior_instances`), and blast doors/hangars (`emit_blast_door_and_hangar_visuals`), unified through a zero-allocation `SceneEmitter` + by-reference `#[inline(never)]` `push_inst`/`push_light` helpers. |
| `src/sim/hud_sync.rs` | 1,791 | `populate_hud`, `build_capital_ship_hud`, `RadarCtx` minimap/expanded-map projection, IFF markers (`populate_iff_markers`), lock-on target HUD (`populate_lock_target_hud`), Marksman 3.0× optical scope rangefinder (`compute_scope_range_m`), infantry crosshair target info (`compute_infantry_target_info_ex`), active capture zone & nearest friendly pad cues. |
| `src/sim/cruiser_ops.rs` | 951 | Capital ship orbital dynamics, interior alert lighting, and relocated `step_cruiser_marines` shipboard marine AI/spawner (`+218` LOC moved from `mod.rs`). |
| `src/sim/shields.rs` | 1,059 | Riot shields & dome shields; routed all 9 `RenderInstance::new(Mat4::from_scale_rotation_translation(...))` calls through shared `scene_emit::push_inst` (`-6` LOC + smaller machine code). |
| `src/sim/tests/` | 12,797 | All 107 `sim::tests` functions cleanly extracted from `src/sim/mod.rs` into 8 domain-focused test files (`core_gameplay.rs`, `cruisers.rs`, `hud_radar.rs`, `indoor_maps.rs`, `infantry_weapons.rs`, `menus_controls.rs`, `vehicles_lock.rs`, `visual_qa.rs`) plus `mod.rs` and shared fixture module `helpers.rs`. |

Unchanged sibling modules (`aim_assist.rs`, `capture.rs`, `combat.rs`, `flight.rs`, `multiplayer.rs`, `tank.rs`, `vehicle_specs.rs`, `weapons.rs`) remain untouched.

## Key Deduplication Wins
1. **Menu & overlay transitions (`src/sim/menus.rs`)**: Consolidated repeated click-sound + haptic feedback (`ui_feedback`), haptics toggle (`toggle_haptics`), pause resume + fire-guard (`resume_playing`), lobby host initialization (`host_lobby_room`), and controls tuning steppers (`apply_controls_tuning_row`) with `#[inline(never)]` on cold paths to avoid code bloat.
2. **Player infantry & boarding (`src/sim/player.rs`)**: Factored `apply_live_class_if_on_foot`, `finish_vehicle_board`, and `apply_infantry_hazard_damage` across water/lava/acid/boarding code paths.
3. **3D scene emission (`src/sim/scene_emit.rs` + `src/sim/shields.rs`)**: Introduced zero-allocation `SceneEmitter` passing `&Vec3`/`&Quat`/`&[f32; N]` by reference into `#[inline(never)]` `push_inst`/`push_light`, shared `emit_culled_opaque`, table-driven cruiser props/beacons/strips/hover-tank parts/trooper limbs, and unified `shields.rs` emission onto `scene_emit::push_inst`.
4. **HUD synchronization (`src/sim/hud_sync.rs`)**: Shared `RadarCtx::push`, `project_minimap_box`, `push_alert`, `push_offscreen`, and `push_iff_marker` helpers across ground, indoor, vehicle, flight, and cruiser HUDs.
5. **Shared test fixtures (`src/sim/tests/helpers.rs`)**: Extracted `make_sim`, `make_sim_ovr`, `make_quiet_sim`, `make_cruiser_sim`, `indoor_ovr`, `quiet_ai`, `silence_cruisers`, `step_idle`, `step_n`, `step_hold`, `key_input`, `press_key`, `tap_key`, `step_gp`, `gp_idle`, `tap_gp`, `click_px`, `click_px_at`, `hover_px_at`, `board_parked_ship`, `board_parked_tank`, `place_player`, `stage_ai_trooper`, `ai_trooper_idx`, `disable_ships`, `disable_tanks`, `build_snap`, `cam_ov`, `weapon_shot`, `make_proj`, `spawn_proj`, `render_shots_if_env`, and `render_same_map_if_env`, cutting **1,527 lines** of test boilerplate while preserving all 107 test functions and 100% of assertions.

## BEFORE → AFTER Line Counts (`wc -l`)

### Per-File Breakdown (`src/sim/`)
| File | BEFORE | AFTER | Delta |
|---|---:|---:|---:|
| `src/sim/mod.rs` | 23,099 | **1,578** | **-21,521 (-93.2%)** |
| `src/sim/camera.rs` | 0 | 530 | +530 |
| `src/sim/menus.rs` | 0 | 900 | +900 |
| `src/sim/player.rs` | 0 | 1,267 | +1,267 |
| `src/sim/scene_emit.rs` | 0 | 2,218 | +2,218 |
| `src/sim/hud_sync.rs` | 0 | 1,791 | +1,791 |
| `src/sim/cruiser_ops.rs` | 733 | 951 | +218 |
| `src/sim/shields.rs` | 1,065 | 1,059 | -6 |
| `src/sim/tests/mod.rs` | 0 | 12 | +12 |
| `src/sim/tests/helpers.rs` | 0 | 455 | +455 |
| `src/sim/tests/core_gameplay.rs` | 0 | 1,368 | +1,368 |
| `src/sim/tests/cruisers.rs` | 0 | 1,696 | +1,696 |
| `src/sim/tests/hud_radar.rs` | 0 | 1,181 | +1,181 |
| `src/sim/tests/indoor_maps.rs` | 0 | 876 | +876 |
| `src/sim/tests/infantry_weapons.rs` | 0 | 2,522 | +2,522 |
| `src/sim/tests/menus_controls.rs` | 0 | 2,420 | +2,420 |
| `src/sim/tests/vehicles_lock.rs` | 0 | 1,537 | +1,537 |
| `src/sim/tests/visual_qa.rs` | 0 | 730 | +730 |
| Other `src/sim/*.rs` (8 unchanged files) | 13,820 | 13,820 | 0 |
| **Total `src/sim/`** | **38,717** | **36,911** | **-1,806 (-4.7%)** |

### Production vs Test Split (Extracted Scope)
- **Production (`mod.rs` + `cruiser_ops.rs` + `shields.rs` → 8 modules)**: `10,573` → `10,294` LOC (**`-279` net production LOC** even with module headers/imports/docs)
- **Test suite (`mod.rs` inline tests → `src/sim/tests/`)**: `14,324` → `12,797` LOC (**`-1,527` net test LOC**, 107/107 tests preserved)

## BEFORE → AFTER Release Binary Sizes

Baseline measured on `origin/main` (`780fac8`):

| Artifact | BEFORE Raw | AFTER Raw | Delta Raw | BEFORE Gzip | AFTER Gzip | Delta Gzip |
|---|---:|---:|---:|---:|---:|---:|
| macOS `target/release/orbital-front` | 1,131,584 B (1,105.06 KiB) | **1,131,584 B** (1,105.06 KiB) | **0 B** (`<= 1,105 KiB`, `< 1,152 KiB`) | 676,191 B | **676,133 B** | **-58 B** |
| WASM `orbital_front_web.wasm` (`+simd128`) | 1,086,706 B (1,061.24 KiB) | **1,082,379 B** (1,057.01 KiB) | **-4,327 B (-4.23 KiB)** | — | **420,006 B** | — |
| Android `liborbital_front_android.so` (`arm64-v8a`) | 1,583,904 B (1,546.78 KiB) | **1,581,200 B** (1,544.14 KiB) | **-2,704 B (-2.64 KiB)** | 866,297 B | **865,194 B** | **-1,103 B** |

## Verification & Guardrails
- `cargo fmt --check` (root, `server/`, `web/wasm/`, `android/rust/`): **PASS**
- `cargo clippy --all-targets -- -D warnings` (root, `server/`, `web/wasm/`, `android/rust/`): **PASS (0 warnings)**
- `cargo test --lib --bins`: **334 passed, 0 failed, 11 ignored** (lib) + **1 passed** (`metal_device_smoke_test`) = **346 root tests** (exact baseline parity, 0 dropped)
- `cargo test --manifest-path server/Cargo.toml`: **15 passed, 0 failed**
- Guardrails:
  - `0` new external crates (`Cargo.toml` / `Cargo.lock` untouched)
  - `0` exported `flt2dec` symbols (`nm -gU target/release/orbital-front | grep -c flt2dec` = `0`)
  - `0` per-frame heap allocations added in hot simulation/snapshot loops
  - Empty `diff -u src/net/protocol.rs server/src/protocol.rs`
  - Exclusive file ownership verified: ONLY files under `src/sim/` and `agent_prds/066-code-size-reorg-sim.md` modified/created.
