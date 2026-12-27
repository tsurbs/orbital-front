# PRD 036: Safe Apple Framework Bindings (`objc2` Ecosystem Migration)

## 1. Objective

Eliminate the hand-rolled Objective-C runtime bridge (`src/platform/objc.rs`, `245` LOC), every raw `objc_msgSend` function-pointer `transmute`, manual selector tables, raw numeric Metal/AppKit enum constants, and manual `retain`/`release` lifecycle boilerplate across all macOS platform and rendering modules, replacing them with minimal-feature, strongly-typed `objc2` Apple framework crates while preserving **100% identical** rendering, windowing, trackpad/cursor-lock, and Xbox controller behavior.

## 2. Curated Dependency Graph (`[target.'cfg(target_os = "macos")'.dependencies]`)

All Apple framework crates are scoped strictly to `target_os = "macos"` with `default-features = false` and exact per-class/per-protocol feature flags (`9` total transitive crates in `cargo tree`, zero `dispatch2` or unrelated subsystems):

| Crate | Version | Enabled Features | Purpose |
|---|---|---|---|
| `objc2` | `0.6.5` | `std` | `MainThreadMarker`, `Retained<T>`, `ProtocolObject<dyn P>`, `autoreleasepool` |
| `objc2-core-foundation` | `0.3.2` | `CFCGTypes`, `objc2` | `CGPoint`, `CGSize`, `CGRect` |
| `objc2-foundation` | `0.3.2` | `NSArray`, `NSDate`, `NSError`, `NSGeometry`, `NSObject`, `NSRunLoop`, `NSString`, `objc2-core-foundation` | `NSString`, `NSArray`, `NSError`, `NSDefaultRunLoopMode` |
| `objc2-quartz-core` | `0.3.2` | `CALayer`, `CAMetalLayer`, `objc2-core-foundation`, `objc2-metal` | `CAMetalLayer`, `CAMetalDrawable`, `setContentsScale` |
| `objc2-metal` | `0.3.2` | `MTLBuffer`, `MTLCommandBuffer`, `MTLCommandEncoder`, `MTLCommandQueue`, `MTLDepthStencil`, `MTLDevice`, `MTLDrawable`, `MTLLibrary`, `MTLPixelFormat`, `MTLRenderCommandEncoder`, `MTLRenderPass`, `MTLRenderPipeline`, `MTLResource`, `MTLStageInputOutputDescriptor`, `MTLTexture`, `MTLTypes` | Complete Metal HDR rendering pipeline |
| `objc2-app-kit` | `0.3.2` | `NSApplication`, `NSEvent`, `NSGraphics`, `NSResponder`, `NSRunningApplication`, `NSView`, `NSWindow`, `objc2-core-foundation`, `objc2-quartz-core` | Native windowing, Retina scale, keyboard/mouse/trackpad events |
| `objc2-game-controller` | `0.3.2` | `GCController`, `GCControllerAxisInput`, `GCControllerButtonInput`, `GCControllerDirectionPad`, `GCControllerElement`, `GCExtendedGamepad`, `GCPhysicalInputProfile` | Native Xbox controller polling |

CoreGraphics cursor-lock remains a 4-symbol `extern "C"` block (`CGAssociateMouseAndMouseCursorPosition`, `CGMainDisplayID`, `CGDisplayHideCursor`, `CGDisplayShowCursor`), avoiding an unnecessary `objc2-core-graphics` dependency.

## 3. Architecture & Per-File Migration Summary

1. **Deleted `src/platform/objc.rs`** (`-245` LOC):
   - Removed raw `Id`/`Sel`/`Class` pointers, 20+ `msg_*` `objc_msgSend` transmutes, manual `AutoreleasePool`, `retain`/`release`, and `nsstring`/`nsstring_to_string`.
2. **Modernized `src/render/metal.rs`** (`2,182 -> 1,842` LOC, `-340` LOC):
   - Replaced untyped `Id` handles and 30+ raw Metal numeric constants with typed `Retained<ProtocolObject<dyn MTLDevice / MTLCommandQueue / MTLCommandBuffer / MTLBuffer / MTLTexture / MTLRenderPipelineState / MTLDepthStencilState>>` and `objc2_metal` enums (`MTLPixelFormat`, `MTLCompareFunction`, `MTLBlendFactor`, `MTLBlendOperation`, `MTLLoadAction`, `MTLStoreAction`, `MTLStorageMode`, `MTLTextureUsage`, `MTLCullMode`, `MTLWinding`, `MTLPrimitiveType`, `MTLIndexType`).
   - Replaced manual `Drop` release chains with RAII `Retained` ownership (`Drop` simply drains in-flight command buffers via `wait_all_slots()`).
   - Typed swapchain attachment via `Option<Retained<CAMetalLayer>>` (eliminating raw `*mut c_void` layer pointers on macOS while keeping `src/main.rs` untouched).
   - Preserved 100% identical reversed-Z (`0.0`, `GreaterEqual`) `RGBA16Float` HDR main pass, `2048x2048` PCF directional shadows, 3-level Kawase bloom (`1/2`, `1/4`, `1/8`), ACES filmic composite, single-draw-call GPU HUD, and offscreen PNG readback.
3. **Modernized `src/platform/macos.rs`** (`660 -> 566` LOC, `-94` LOC):
   - Enforced AppKit main-thread safety with `MainThreadMarker::new()` and typed `Retained<NSApplication>`, `Retained<NSWindow>`, `Retained<CAMetalLayer>`.
   - Replaced raw event/modifier integer masks with typed `NSEventType`, `NSEventMask::Any`, `NSEventModifierFlags`, `NSWindowStyleMask`, `NSBackingStoreType`, and `NSApplicationActivationPolicy::Regular`.
   - `probe_device()` now contains zero `unsafe` code.
   - Preserved 100% identical MacBook precise trackpad scroll scaling, Retina backing-scale sync, window resize handling, focus-loss input clearing, and 2-event cursor-lock warp-spike settling.
4. **Modernized `src/platform/gamepad.rs`** (`636 -> 510` LOC, `-126` LOC):
   - Replaced the 28-entry NUL-separated `SEL_BLOB` table, `sel_registerName`, `respondsToSelector:`, and raw `objc_msgSend` casts with a zero-state `GamepadPoller` calling `GCController::controllers()`, `extendedGamepad()`, `leftThumbstick()`, `rightThumbstick()`, `leftTrigger()`, `rightTrigger()`, `buttonA..Y`, `leftShoulder()`, `rightShoulder()`, `leftThumbstickButton()`, `rightThumbstickButton()`, `dpad()`, `buttonMenu()`, and `buttonOptions()`.
   - Preserved all pure-Rust deadzone, precision aim response curve, trigger hysteresis, hot-plug disconnect zeroing, and unit tests verbatim.
5. **Untouched Parallel-Work Files**:
   - `src/math.rs` and `src/main.rs` were left 100% untouched for parallel PRD 035 (`@deps-core-eng`).

## 4. Quantitative Deltas & Safety Audit

| File | LOC Before | LOC After | ΔLOC | `unsafe` Occurrences Before -> After | Raw `objc_msgSend` Before -> After |
|---|---:|---:|---:|---:|---:|
| `src/platform/objc.rs` | 245 | 0 *(deleted)* | `-245` | `79 -> 0` | `21 -> 0` |
| `src/platform/macos.rs` | 660 | 566 | `-94` | `20 -> 6` | `3 -> 0` |
| `src/platform/gamepad.rs` | 636 | 510 | `-126` | `22 -> 5` | `3 -> 0` |
| `src/render/metal.rs` | 2,182 | 1,842 | `-340` | `100 -> 17` | `18 -> 0` |
| `src/platform/mod.rs` + `src/render/mod.rs` | 164 | 167 | `+3` | `0 -> 0` | `0 -> 0` |
| **Total (`src/`)** | **3,887** | **3,085** | **`-802`** | **`221 -> 28` (`-87.3%`)** | **`45 -> 0` (`-100%`)** |

## 5. Binary Size, Performance & Visual Verification

Measured on Apple M1 Pro (`aarch64-apple-darwin`, Rust `1.95.0`, `[profile.release]` `opt-level = "z"`, `lto = "fat"`, `strip = true`):

| Metric | Baseline (`c90605b`) | PRD 036 (`objc2`) | Delta / Budget |
|---|---:|---:|---|
| Stripped release binary | `782,208 B` (`763.9 KiB`) | `799,312 B` (`780.6 KiB`) | `+17,104 B` (+1 arm64 page; `81.3 KiB` under `860 KiB` CI cap) |
| Gzipped release binary | `465,100 B` (`454.2 KiB`) | `473,170 B` (`462.1 KiB`) | `+8,070 B` (`+1.7%`) |
| Mach-O `__TEXT` segment | `720,896 B` (44 pages) | `737,280 B` (45 pages) | `+16,384 B` (+1 page; `__text` `+7,748 B`) |
| Exported `flt2dec` symbols (`nm -gU`) | `0` | `0` | `0` (verified in CI) |
| Raw `objc_msgSend` in `src/` | `45` | `0` | `0` (enforced in CI) |
| Unit tests (`cargo test`) | `208 / 208` | `208 / 208` | 100% pass (incl. Metal offscreen & GameController smoke tests) |
| 120-frame Mixed GPU bench (`1280x720`) | — | `234.0 FPS` (`p50 3.22 ms`, `51.4` draws, `1,380` inst) | `> 200 FPS` |
| 120-frame Indoor Large GPU bench (`1280x720`) | — | `344.9 FPS` (`p50 1.89 ms`, `37.8` draws, `1,533` inst) | `> 300 FPS` |

### Visual Capture Sanity Inspection (`--capture-dir`)
All 7 tour captures (`01_title_overview` through `07_telemetry_and_hud`) rendered cleanly via the `objc2-metal` offscreen PNG readback pipeline and were visually inspected:
- `02_ground_infantry_combat.png`: crisp `2048x2048` directional shadows, HDR blaster/beacon Kawase bloom, ACES dusk tonemapping, and pixel-sharp GPU HUD & radar.
- `05_orbital_space_battle.png`: procedural starfield, curved planet horizon, capital cruisers, and flight targeting reticle.
- `06_reentry_dive.png`: atmospheric re-entry plasma streaks, volumetric cloud deck, and altitude ladder.
- `07_telemetry_and_hud.png`: crisp 5x7 bitmap font F3 telemetry overlay and target-lock brackets.

## 6. CI Guardrails (`.github/workflows/ci.yml`)

Added automated checks in `build-and-test`:
1. Fails if any raw `objc_msgSend` reappears in `src/`.
2. Audits `cargo tree --depth 1` against the curated direct dependency allowlist (`objc2*` Apple crates + PRD 035 core utility crates).
3. Verifies `0` exported `flt2dec` symbols (`nm -gU`) and enforces the existing `860 KiB` (`880,640 B`) stripped binary cap.
