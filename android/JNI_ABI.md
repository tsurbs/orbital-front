# ORBITAL FRONT — Native Android JNI ABI Specification (`android/rust`)

`liborbital_front_android.so` is a standalone `aarch64-linux-android` `cdylib` built with **zero external Android, JNI, OpenGL, or audio crates**. It embeds the full pure-Rust 60 Hz simulation, raw OpenGL ES 3.0 5-pass HDR PBR renderer (`libGLESv3.so`), low-latency `AAudio` stereo synthesizer (`libaaudio.so`, API 26+), and `logcat` diagnostics (`liblog.so`).

This document is the exact contract between **Track 1 (`android-core-eng`, Rust engine)** and **Track 2 (`android-app-eng`, Kotlin/Android shell)**.

---

## 1. Library Loading (`JNI_OnLoad`)

Load the shared library inside `NativeBridge`'s `init` block on the main/UI thread (before calling any `native*` method):

```kotlin
package com.theourban.orbitalfront

object NativeBridge {
    init {
        System.loadLibrary("orbital_front_android")
    }
    // ... external fun declarations below ...
}
```

When `System.loadLibrary("orbital_front_android")` executes:
1. `JNI_OnLoad` runs on the application's classloader thread.
2. It caches `JavaVM*` and a global reference to `com/theourban/orbitalfront/HttpWsBridge` plus all 5 `@JvmStatic` method IDs.
3. **Important**: Ensure `com.theourban.orbitalfront.HttpWsBridge` is kept by ProGuard/R8 (never stripped or obfuscated) so `FindClass("com/theourban/orbitalfront/HttpWsBridge")` succeeds in release builds!

---

## 2. Rust → Kotlin Multiplayer Bridge (`com.theourban.orbitalfront.HttpWsBridge`)

Rust invokes the following **5 `@JvmStatic` methods** on `object HttpWsBridge` from the GL/sim thread (safe to attach/detach any native thread). Each call **must be non-blocking** (dispatch immediately to an `OkHttpClient` / background executor) and deliver results asynchronously via `NativeBridge.nativeNet*`:

```kotlin
package com.theourban.orbitalfront

object HttpWsBridge {
    @JvmStatic fun httpGet(reqId: Int, url: String) { ... }
    @JvmStatic fun httpPost(reqId: Int, url: String, body: String) { ... }
    @JvmStatic fun wsConnect(connId: Int, url: String) { ... }
    @JvmStatic fun wsSend(connId: Int, data: ByteArray) { ... }
    @JvmStatic fun wsClose(connId: Int) { ... }
}
```

| Method | Exact JNI Descriptor | Semantics |
|---|---|---|
| `httpGet` | `(ILjava/lang/String;)V` | Asynchronous HTTP(S) `GET` with `Accept: application/json` (8s timeout). On completion, call `NativeBridge.nativeNetHttpDone(reqId, statusCode, bodyBytes, rttMs)`. On network exception/timeout, call `nativeNetHttpDone(reqId, 0, errMsgUtf8Bytes, 0)`. |
| `httpPost` | `(ILjava/lang/String;Ljava/lang/String;)V` | Asynchronous HTTP(S) `POST` with `Content-Type: application/json; charset=utf-8` and UTF-8 `body`. Report result via `NativeBridge.nativeNetHttpDone(...)`. |
| `wsConnect` | `(ILjava/lang/String;)V` | Open a binary WebSocket to `url` (supports both `wss://orbital-front-mp-124864086606.us-east1.run.app/ws?...` and local `ws://...`) and store in a thread-safe map keyed by `connId`. Wire callbacks: `onOpen -> nativeNetWsOpen(connId)`, `onMessage(ByteString) -> nativeNetWsMessage(connId, bytes.toByteArray())`, `onClosing/onClosed -> nativeNetWsClose(connId, code)`, `onFailure -> nativeNetWsError(connId, t.message)`. |
| `wsSend` | `(I[B)V` | Send a binary WebSocket frame (`ByteString.of(*data)`) on `connId` if open. |
| `wsClose` | `(I)V` | Close (`code = 1000`) and remove `connId` from the active WebSocket map. |

---

## 3. Kotlin → Rust Entrypoints (`com.theourban.orbitalfront.NativeBridge`)

Declare all 22 `external fun` methods on `object NativeBridge` in package `com.theourban.orbitalfront`:

```kotlin
package com.theourban.orbitalfront

object NativeBridge {
    init {
        System.loadLibrary("orbital_front_android")
    }

    // Lifecycle & GLES3 Renderer
    @JvmStatic external fun nativeInit(seed: Int, width: Int, height: Int, configDir: String)
    @JvmStatic external fun nativeSurfaceCreated()
    @JvmStatic external fun nativeSurfaceChanged(width: Int, height: Int)
    @JvmStatic external fun nativeFrame(dtSec: Float): Int
    @JvmStatic external fun nativeOnPause()
    @JvmStatic external fun nativeOnResume()
    @JvmStatic external fun nativeDestroy()

    // Input
    @JvmStatic external fun nativeKey(keyIdx: Int, down: Boolean)
    @JvmStatic external fun nativeTextChar(ascii: Int)
    @JvmStatic external fun nativeBackspace()
    @JvmStatic external fun nativeTouchMove(active: Boolean, strafe: Float, forward: Float)
    @JvmStatic external fun nativeMouseMove(x: Float, y: Float, dx: Float, dy: Float)
    @JvmStatic external fun nativeMouseButton(btn: Int, down: Boolean)
    @JvmStatic external fun nativeGamepad(
        connected: Boolean,
        lx: Float,
        ly: Float,
        rx: Float,
        ry: Float,
        lt: Float,
        rt: Float,
        mask: Int,
    )

    // Hardware Keyboard, Performance Mode & Haptics
    @JvmStatic external fun nativeSetHardwareKeyboard(connected: Boolean)
    @JvmStatic external fun nativeSetPerfMode(perf: Boolean)
    @JvmStatic external fun nativeTakeHaptic(): Int

    // Multiplayer Async Callbacks (called by HttpWsBridge from OkHttp threads)
    @JvmStatic external fun nativeNetHttpDone(reqId: Int, status: Int, body: ByteArray?, rttMs: Int)
    @JvmStatic external fun nativeNetWsOpen(connId: Int)
    @JvmStatic external fun nativeNetWsMessage(connId: Int, data: ByteArray?)
    @JvmStatic external fun nativeNetWsClose(connId: Int, code: Int)
    @JvmStatic external fun nativeNetWsError(connId: Int, message: String?)
}
```

### 3.1 Exact Exported C-ABI Symbols & JNI Signatures

| Exported Symbol (`liborbital_front_android.so`) | JNI Descriptor | Threading & Notes |
|---|---|---|
| `JNI_OnLoad` | `(JavaVM*, void*) -> jint` | Called automatically by JVM on `System.loadLibrary`. Returns `JNI_VERSION_1_6` (`0x00010006`). |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeInit` | `(IIILjava/lang/String;)V` | Call once before GL surface creation. `configDir` = `context.filesDir.absolutePath`; loads/saves `<configDir>/controls.cfg`. Starts `AAudio` low-latency stream. `perf_mode` defaults to `true`. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeSurfaceCreated` | `()V` | Call on **GL thread** inside `GLSurfaceView.Renderer.onSurfaceCreated`. Compiles all 10 GLES 3.00 programs, uploads 4 procedural textures + 48 meshes, creates shadow/HDR/bloom FBOs. Safe to call repeatedly across EGL context loss/resume. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeSurfaceChanged` | `(II)V` | Call on **GL thread** inside `GLSurfaceView.Renderer.onSurfaceChanged(w, h)`. Recreates size-dependent HDR & bloom targets when viewport size changes. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeFrame` | `(F)I` | Call on **GL thread** inside `GLSurfaceView.Renderer.onDrawFrame`. Steps fixed 60 Hz sim, updates grass, hot-swaps rebuilt maps, saves dirty `controls.cfg`, and renders all 5 GLES3 HDR passes. Returns flags bitmask (Section 4). |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeOnPause` | `()V` | Call in `Activity.onPause()`. Clears held inputs and immediately pauses/releases `AAudio` hardware. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeOnResume` | `()V` | Call in `Activity.onResume()`. Resumes/reopens low-latency `AAudio` stream. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeDestroy` | `()V` | Call in `Activity.onDestroy()` (when `isFinishing`). Disconnects multiplayer, closes `AAudio`, frees engine state. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeKey` | `(IZ)V` | Press/release a key (`keyIdx` in `0..=42`, Section 5). Thread-safe via engine mutex. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeTextChar` | `(I)V` | Push one ASCII byte (`0..=127`) into Lobby room code input. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeBackspace` | `()V` | Signal Backspace in Lobby text input. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeTouchMove` | `(ZFF)V` | Analog virtual left-stick movement (`strafe` right+, `forward` up+, in `[-1, 1]`; `active = false` zeroes movement). |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeMouseMove` | `(FFFF)V` | `x, y`: top-left surface pixels (`0..width`, `0..height`); `dx, dy`: relative drag pixels for touch-look / mouse aim (automatically active whenever `in_gameplay` is true or a button is held). |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeMouseButton` | `(IZ)V` | `0` = left (menu tap / fire), `1` = middle, `2` = right (zoom / ADS). |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeGamepad` | `(ZFFFFFFI)V` | Hardware Bluetooth/USB gamepad state. **`ly` and `ry` use `+1.0 = up`, `-1.0 = down`** (negate Android `AXIS_Y` and `AXIS_RZ`!). `lt`/`rt` in `[0.0, 1.0]`. `mask` bits in Section 6. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeSetHardwareKeyboard` | `(Z)V` | Updates physical hardware keyboard presence/activity (`true` = external keyboard connected or typed -> enables keyboard prompts & 3-tab Controls; `false` = touch-only mobile UI with zero keyboard clutter). |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeSetPerfMode` | `(Z)V` | Call on **GL thread** (e.g. via `glSurfaceView.queueEvent { ... }`)! Live-switches `PERF` (`1024` 4-tap PCF shadows, bloom off, `0.55x` grass fade) vs `HIGH` (`2048` 12-tap Vogel PCF, 3-level Kawase bloom, `1.0x` grass fade). |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeTakeHaptic` | `()I` | Returns and clears the latest packed 32-bit haptic cue (`0` = none). Bit layout in Section 7. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeNetHttpDone` | `(II[BI)V` | Safe to call from any OkHttp thread. `status = 0` indicates network failure (`body` may hold UTF-8 error message). |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsOpen` | `(I)V` | Safe to call from any OkHttp thread. Rust immediately flushes queued `ClientMsg::Join` via `HttpWsBridge.wsSend`. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsMessage` | `(I[B)V` | Safe to call from any OkHttp thread. Delivers an incoming binary WebSocket frame. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsClose` | `(II)V` | Safe to call from any OkHttp thread. Signals WebSocket close with RFC 6455 `code`. |
| `Java_com_theourban_orbitalfront_NativeBridge_nativeNetWsError` | `(ILjava/lang/String;)V` | Safe to call from any OkHttp thread. Signals WebSocket failure with optional error text. |

---

## 4. `nativeFrame(dtSec)` Return Bitmask

| Bit | Mask | Constant | Semantics |
|---:|---:|---|---|
| `0` | `1 << 0` (`1`) | `FLAG_IN_GAMEPLAY` | `1` when in `GamePhase::Playing` (show touch combat controls; enable touch-look). `0` in Title / Lobby / Pause / Controls / Victory (route taps as `nativeMouseMove` + `nativeMouseButton(0, ...)`). |
| `1` | `1 << 1` (`2`) | `FLAG_IN_LOBBY_TEXT_INPUT` | `1` when Lobby room-code input is focused (show Android soft keyboard and route printable ASCII to `nativeTextChar` & Backspace to `nativeBackspace`). |
| `2` | `1 << 2` (`4`) | `FLAG_PERF_MODE` | `1` when renderer is in mobile `PERF` mode (default `true` on Android), `0` when in `HIGH` mode. |
| `3` | `1 << 3` (`8`) | `FLAG_HAPTICS_ENABLED` | `1` when in-game haptics are enabled (`[H]` / Pause menu toggle). |

---

## 5. `nativeKey(keyIdx, down)` Key Index Table (`0..=42`)

Identical to `web/wasm/ABI.md`:

| `keyIdx` | Key | `keyIdx` | Key | `keyIdx` | Key | `keyIdx` | Key |
|---:|---|---:|---|---:|---|---:|---|
| `0` | `W` | `11` | `Shift` (Sprint/Boost) | `22` | `ArrowRight` | `33` | `BracketRight` (`]`) |
| `1` | `A` | `12` | `Control` | `23` | `ArrowUp` | `34` | `T` |
| `2` | `S` | `13` | `Tab` | `24` | `ArrowDown` | `35` | `P` |
| `3` | `D` | `14` | `Enter` | `25` | `F` | `36` | `N` |
| `4` | `Q` (Ordnance) | `15` | `Escape` (Pause) | `26` | `I` | `37` | `B` |
| `5` | `E` (Board/Interact) | `16` | `F3` (Telemetry) | `27` | `J` | `38` | `M` (Tactical Map) |
| `6` | `R` (Swap Weapon) | `17` | `1` | `28` | `K` | `39` | `5` |
| `7` | `V` | `18` | `2` | `29` | `L` | `40` | `6` |
| `8` | `C` (Dodge/Roll) | `19` | `3` | `30` | `Z` | `41` | `H` (Haptics Toggle) |
| `9` | `G` | `20` | `4` | `31` | `Alt` | `42` | `X` (Target Lock) |
| `10` | `Space` (Jump/Jet) | `21` | `ArrowLeft` | `32` | `BracketLeft` (`[`) | | |

---

## 6. `nativeGamepad` `mask` Bit Layout

Identical to `web/wasm/ABI.md`:

| Bit | Mask | Standard Gamepad Button | Android `KeyEvent` |
|---:|---:|---|---|
| `0` | `1 << 0` | `A` | `KEYCODE_BUTTON_A` |
| `1` | `1 << 1` | `B` | `KEYCODE_BUTTON_B` |
| `2` | `1 << 2` | `X` | `KEYCODE_BUTTON_X` |
| `3` | `1 << 3` | `Y` | `KEYCODE_BUTTON_Y` |
| `4` | `1 << 4` | `LB` | `KEYCODE_BUTTON_L1` |
| `5` | `1 << 5` | `RB` | `KEYCODE_BUTTON_R1` |
| `6` | `1 << 6` | `L3` | `KEYCODE_BUTTON_THUMBL` |
| `7` | `1 << 7` | `R3` | `KEYCODE_BUTTON_THUMBR` |
| `8` | `1 << 8` | `DpadUp` | `KEYCODE_DPAD_UP` / `AXIS_HAT_Y < -0.5` |
| `9` | `1 << 9` | `DpadDown` | `KEYCODE_DPAD_DOWN` / `AXIS_HAT_Y > 0.5` |
| `10` | `1 << 10` | `DpadLeft` | `KEYCODE_DPAD_LEFT` / `AXIS_HAT_X < -0.5` |
| `11` | `1 << 11` | `DpadRight` | `KEYCODE_DPAD_RIGHT` / `AXIS_HAT_X > 0.5` |
| `12` | `1 << 12` | `Menu` / Start | `KEYCODE_BUTTON_START` |
| `13` | `1 << 13` | `View` / Back | `KEYCODE_BUTTON_SELECT` / `KEYCODE_BACK` |

---

## 7. `nativeTakeHaptic()` Packed 32-Bit Rumble Format

Returns `0` when no haptic cue fired on the last frame. Otherwise unpack as unsigned 32-bit fields (zero ABI breakage from PRD 056 -> PRD 062):

- `durationMs = packed and 0xFF` (`1..=255` ms)
- `strong = ((packed ushr 8) and 0xFF)` (`0..=255`, low-frequency heavy actuator)
- `weak = ((packed ushr 16) and 0xFF)` (`0..=255`, high-frequency crisp actuator)
- `cueTag = ((packed ushr 24) and 0xFF)` (`1..=22`, where `cueId = cueTag - 1`: `1..=11` original cues + `12..=22` PRD 062 rich combat/vehicle/movement/explosion cues)

On Android `Vibrator` / `VibratorManager` (API 26+), `HapticsBridge` drives crisp multi-beat `VibrationEffect.createWaveform(...)` patterns for signature high-impact cues (`KillConfirm` `1`, `ShieldBreak` `2`, `CpCapture` `3`, `HeadshotConfirm` `15`, `SubsystemDestroy` `21`, `PlayerEliminated` `22`) across both dual-motor controllers (API 31+ `CombinedVibration`) and Android phones, while keeping snappy `VibrationEffect.createOneShot(...)` for rapid combat ticks.
