package com.theourban.orbitalfront

/**
 * Exact 1:1 JNI entrypoint binding to `liborbital_front_android.so` (see `android/JNI_ABI.md`).
 *
 * Loading `orbital_front_android` triggers `JNI_OnLoad`, which caches `JavaVM*` and
 * `com/theourban/orbitalfront/HttpWsBridge` static method IDs for Rust -> Kotlin networking.
 */
object NativeBridge {
    const val FLAG_IN_GAMEPLAY: Int = 1 shl 0
    const val FLAG_IN_LOBBY_TEXT_INPUT: Int = 1 shl 1
    const val FLAG_PERF_MODE: Int = 1 shl 2
    const val FLAG_HAPTICS_ENABLED: Int = 1 shl 3

    // Key indices matching `android/JNI_ABI.md` Section 5 (0..=42)
    const val KEY_W: Int = 0
    const val KEY_A: Int = 1
    const val KEY_S: Int = 2
    const val KEY_D: Int = 3
    const val KEY_Q: Int = 4
    const val KEY_E: Int = 5
    const val KEY_R: Int = 6
    const val KEY_V: Int = 7
    const val KEY_C: Int = 8
    const val KEY_G: Int = 9
    const val KEY_SPACE: Int = 10
    const val KEY_SHIFT: Int = 11
    const val KEY_CTRL: Int = 12
    const val KEY_TAB: Int = 13
    const val KEY_ENTER: Int = 14
    const val KEY_ESCAPE: Int = 15
    const val KEY_F3: Int = 16
    const val KEY_1: Int = 17
    const val KEY_2: Int = 18
    const val KEY_3: Int = 19
    const val KEY_4: Int = 20
    const val KEY_LEFT: Int = 21
    const val KEY_RIGHT: Int = 22
    const val KEY_UP: Int = 23
    const val KEY_DOWN: Int = 24
    const val KEY_F: Int = 25
    const val KEY_I: Int = 26
    const val KEY_J: Int = 27
    const val KEY_K: Int = 28
    const val KEY_L: Int = 29
    const val KEY_Z: Int = 30
    const val KEY_ALT: Int = 31
    const val KEY_BRACKET_LEFT: Int = 32
    const val KEY_BRACKET_RIGHT: Int = 33
    const val KEY_T: Int = 34
    const val KEY_P: Int = 35
    const val KEY_N: Int = 36
    const val KEY_B: Int = 37
    const val KEY_M: Int = 38
    const val KEY_5: Int = 39
    const val KEY_6: Int = 40
    const val KEY_H: Int = 41
    const val KEY_X: Int = 42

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

    // Multiplayer Async Callbacks (called by HttpWsBridge from background threads)
    @JvmStatic external fun nativeNetHttpDone(reqId: Int, status: Int, body: ByteArray?, rttMs: Int)
    @JvmStatic external fun nativeNetWsOpen(connId: Int)
    @JvmStatic external fun nativeNetWsMessage(connId: Int, data: ByteArray?)
    @JvmStatic external fun nativeNetWsClose(connId: Int, code: Int)
    @JvmStatic external fun nativeNetWsError(connId: Int, message: String?)
}
