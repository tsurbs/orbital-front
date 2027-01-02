package com.theourban.orbitalfront

import android.app.Activity
import android.content.Context
import android.content.res.Configuration
import android.graphics.Color
import android.opengl.GLSurfaceView
import android.os.Build
import android.os.Bundle
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.Gravity
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputConnectionWrapper
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.FrameLayout
import javax.microedition.khronos.egl.EGLConfig
import javax.microedition.khronos.opengles.GL10

/**
 * Zero-bloat fullscreen landscape native Android shell for ORBITAL FRONT.
 *
 * Hosts a GLES 3.0 `GLSurfaceView`, custom multi-touch `TouchOverlayView`, hidden soft-keyboard
 * `EditText` for online room codes, `GamepadHandler`, and `HapticsBridge`.
 */
class MainActivity : Activity(), GLSurfaceView.Renderer {

    private companion object {
        const val DEFAULT_SEED: Int = 2026
        var engineInitialized: Boolean = false
    }

    private lateinit var glView: GLSurfaceView
    private lateinit var touchOverlay: TouchOverlayView
    private lateinit var lobbyEditText: EditText
    private lateinit var gamepadHandler: GamepadHandler
    private lateinit var hapticsBridge: HapticsBridge

    private var lastFrameNs: Long = 0L
    private var lastFlags: Int = -1
    @Volatile
    private var currentPerfMode: Boolean = true
    private var inLobbyTextInput: Boolean = false
    private var suppressTextWatcher: Boolean = false

    /**
     * Hidden EditText that intercepts OEM IME `deleteSurroundingText` calls on an empty buffer
     * (e.g. Samsung Keyboard / SwiftKey) and forwards them directly to `NativeBridge.nativeBackspace`.
     */
    private inner class LobbyHiddenEditText(context: Context) : EditText(context) {
        override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
            val base = super.onCreateInputConnection(outAttrs) ?: return null
            return object : InputConnectionWrapper(base, true) {
                override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
                    if (inLobbyTextInput && beforeLength > 0 && length() == 0) {
                        repeat(beforeLength.coerceAtMost(8)) {
                            NativeBridge.nativeBackspace()
                        }
                        return true
                    }
                    return super.deleteSurroundingText(beforeLength, afterLength)
                }
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            val lp = window.attributes
            lp.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            window.attributes = lp
        }

        hapticsBridge = HapticsBridge(this)
        gamepadHandler = GamepadHandler(
            onGamepadActivity = {
                runOnUiThread {
                    if (::touchOverlay.isInitialized) {
                        touchOverlay.hideForGamepad()
                    }
                }
            },
        )

        val dm = resources.displayMetrics
        val initW = maxOf(dm.widthPixels, dm.heightPixels).coerceAtLeast(1)
        val initH = minOf(dm.widthPixels, dm.heightPixels).coerceAtLeast(1)
        if (!engineInitialized) {
            NativeBridge.nativeInit(DEFAULT_SEED, initW, initH, filesDir.absolutePath)
            engineInitialized = true
        }
        NativeBridge.nativeSetHardwareKeyboard(hasPhysicalHardwareKeyboard(resources.configuration))

        glView = GLSurfaceView(this).apply {
            setEGLContextClientVersion(3)
            setEGLConfigChooser(8, 8, 8, 8, 24, 0)
            preserveEGLContextOnPause = true
            setRenderer(this@MainActivity)
            renderMode = GLSurfaceView.RENDERMODE_CONTINUOUSLY
        }

        touchOverlay = TouchOverlayView(
            context = this,
            onTogglePerfMode = {
                val next = !currentPerfMode
                currentPerfMode = next
                NativeBridge.nativeSetPerfMode(next)
            },
            onTouchActivity = {
                gamepadHandler.onTouchActivity()
            },
        )

        lobbyEditText = buildHiddenLobbyInput()

        val root = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
            addView(
                glView,
                FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT,
                ),
            )
            addView(
                touchOverlay,
                FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT,
                ),
            )
            addView(
                lobbyEditText,
                FrameLayout.LayoutParams(1, 1, Gravity.TOP or Gravity.START),
            )
        }

        root.setOnApplyWindowInsetsListener { _, insets ->
            val cutout = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                insets.displayCutout
            } else {
                null
            }
            touchOverlay.setSafeInsets(
                left = cutout?.safeInsetLeft ?: 0,
                top = cutout?.safeInsetTop ?: 0,
                right = cutout?.safeInsetRight ?: 0,
                bottom = cutout?.safeInsetBottom ?: 0,
            )
            insets
        }

        setContentView(root)
        applyImmersiveFullscreen()
    }

    private fun buildHiddenLobbyInput(): EditText = LobbyHiddenEditText(this).apply {
        alpha = 0f
        isCursorVisible = false
        setBackgroundColor(Color.TRANSPARENT)
        inputType = InputType.TYPE_CLASS_TEXT or
            InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or
            InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_DONE
        setOnEditorActionListener { _, actionId, _ ->
            if (actionId == EditorInfo.IME_ACTION_DONE || actionId == EditorInfo.IME_ACTION_GO) {
                pulseKey(NativeBridge.KEY_ENTER)
                hideSoftKeyboard()
                true
            } else {
                false
            }
        }
        addTextChangedListener(
            object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
                override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
                override fun afterTextChanged(s: Editable?) {
                    if (suppressTextWatcher || s == null || !inLobbyTextInput) return
                    val text = s.toString()
                    if (text.isEmpty()) return
                    for (ch in text) {
                        val code = ch.code
                        if (code in 32..126) {
                            NativeBridge.nativeTextChar(code)
                        }
                    }
                    suppressTextWatcher = true
                    s.clear()
                    suppressTextWatcher = false
                }
            },
        )
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (engineInitialized) {
            NativeBridge.nativeSetHardwareKeyboard(hasPhysicalHardwareKeyboard(newConfig))
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            applyImmersiveFullscreen()
        }
    }

    override fun onResume() {
        super.onResume()
        applyImmersiveFullscreen()
        NativeBridge.nativeOnResume()
        glView.onResume()
    }

    override fun onPause() {
        hideSoftKeyboard()
        touchOverlay.clearAllInputs()
        gamepadHandler.reset()
        glView.onPause()
        NativeBridge.nativeOnPause()
        super.onPause()
    }

    override fun onDestroy() {
        if (isFinishing) {
            NativeBridge.nativeDestroy()
            engineInitialized = false
        }
        super.onDestroy()
    }

    // =========================================================================
    // GLSurfaceView.Renderer (GL Thread)
    // =========================================================================

    override fun onSurfaceCreated(gl: GL10?, config: EGLConfig?) {
        lastFrameNs = 0L
        NativeBridge.nativeSurfaceCreated()
    }

    override fun onSurfaceChanged(gl: GL10?, width: Int, height: Int) {
        touchOverlay.setSurfaceSize(width, height)
        NativeBridge.nativeSurfaceChanged(width, height)
    }

    override fun onDrawFrame(gl: GL10?) {
        val now = System.nanoTime()
        val dtSec = if (lastFrameNs == 0L) {
            1f / 60f
        } else {
            ((now - lastFrameNs) * 1e-9f).coerceIn(0f, 0.1f)
        }
        lastFrameNs = now

        val flags = NativeBridge.nativeFrame(dtSec)

        val haptic = NativeBridge.nativeTakeHaptic()
        if (haptic != 0) {
            hapticsBridge.trigger(haptic, gamepadHandler.activeDeviceId)
        }

        if (flags != lastFlags) {
            lastFlags = flags
            val nextGameplay = (flags and NativeBridge.FLAG_IN_GAMEPLAY) != 0
            val nextLobbyText = (flags and NativeBridge.FLAG_IN_LOBBY_TEXT_INPUT) != 0
            val nextPerf = (flags and NativeBridge.FLAG_PERF_MODE) != 0
            val nextHaptics = (flags and NativeBridge.FLAG_HAPTICS_ENABLED) != 0
            runOnUiThread {
                currentPerfMode = nextPerf
                touchOverlay.updateState(nextGameplay, nextPerf, nextHaptics)
                if (nextLobbyText != inLobbyTextInput) {
                    inLobbyTextInput = nextLobbyText
                    if (nextLobbyText) {
                        showSoftKeyboard()
                    } else {
                        hideSoftKeyboard()
                    }
                }
            }
        }
    }

    // =========================================================================
    // Hardware Gamepad, Keyboard & Back Button Routing
    // =========================================================================

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean {
        if (gamepadHandler.onGenericMotionEvent(ev)) {
            return true
        }
        return super.dispatchGenericMotionEvent(ev)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (gamepadHandler.onKeyEvent(event)) {
            return true
        }

        val action = event.action
        val keyCode = event.keyCode

        // Back button -> Escape inside gameplay/menus (never exits accidentally)
        if (keyCode == KeyEvent.KEYCODE_BACK) {
            if (action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
                NativeBridge.nativeKey(NativeBridge.KEY_ESCAPE, true)
            } else if (action == KeyEvent.ACTION_UP) {
                NativeBridge.nativeKey(NativeBridge.KEY_ESCAPE, false)
            }
            return true
        }

        if (inLobbyTextInput) {
            if (action == KeyEvent.ACTION_DOWN) {
                if (keyCode == KeyEvent.KEYCODE_DEL) {
                    NativeBridge.nativeBackspace()
                    return true
                }
                if (keyCode == KeyEvent.KEYCODE_ENTER || keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER) {
                    pulseKey(NativeBridge.KEY_ENTER)
                    hideSoftKeyboard()
                    return true
                }
                val ch = event.unicodeChar
                if (ch in 32..126) {
                    NativeBridge.nativeTextChar(ch)
                    return true
                }
            }
        }

        val mapped = mapAndroidKeyCode(keyCode)
        if (mapped >= 0) {
            if (action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
                if (isGenuineHardwareKeyboardEvent(event)) {
                    NativeBridge.nativeSetHardwareKeyboard(true)
                }
                NativeBridge.nativeKey(mapped, true)
                return true
            } else if (action == KeyEvent.ACTION_UP) {
                NativeBridge.nativeKey(mapped, false)
                return true
            }
        }
        return super.dispatchKeyEvent(event)
    }

    private fun hasPhysicalHardwareKeyboard(config: Configuration): Boolean {
        for (id in InputDevice.getDeviceIds()) {
            val dev = InputDevice.getDevice(id) ?: continue
            if (dev.isVirtual) continue
            val src = dev.sources
            val isKeyboard = (src and InputDevice.SOURCE_KEYBOARD) == InputDevice.SOURCE_KEYBOARD
            val isGamepad = (src and InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
                (src and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
            if (!isKeyboard || isGamepad || dev.keyboardType != InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
                continue
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                if (dev.isExternal) return true
            } else {
                val lower = dev.name.lowercase()
                val isInternal = lower.contains("qwerty") ||
                    lower.contains("virtual") ||
                    lower.contains("gpio") ||
                    lower.contains("qpnp")
                if (!isInternal) return true
            }
        }
        val isEmulator = Build.FINGERPRINT.contains("generic", ignoreCase = true) ||
            Build.FINGERPRINT.contains("emulator", ignoreCase = true) ||
            Build.HARDWARE.contains("ranchu", ignoreCase = true) ||
            Build.HARDWARE.contains("goldfish", ignoreCase = true)
        return !isEmulator &&
            config.keyboard == Configuration.KEYBOARD_QWERTY &&
            config.hardKeyboardHidden == Configuration.HARDKEYBOARDHIDDEN_NO
    }

    private fun isGenuineHardwareKeyboardEvent(event: KeyEvent): Boolean {
        if ((event.flags and KeyEvent.FLAG_SOFT_KEYBOARD) != 0) return false
        if (event.deviceId == KeyCharacterMap.VIRTUAL_KEYBOARD) return false
        val dev = event.device ?: return false
        if (dev.isVirtual) return false
        val src = dev.sources
        val isKeyboard = (src and InputDevice.SOURCE_KEYBOARD) == InputDevice.SOURCE_KEYBOARD
        val isGamepad = (src and InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
            (src and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
        return isKeyboard && !isGamepad
    }

    private fun pulseKey(keyIdx: Int) {
        NativeBridge.nativeKey(keyIdx, true)
        glView.postDelayed({ NativeBridge.nativeKey(keyIdx, false) }, 45L)
    }

    private fun showSoftKeyboard() {
        lobbyEditText.requestFocus()
        val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
        imm?.showSoftInput(lobbyEditText, InputMethodManager.SHOW_IMPLICIT)
    }

    private fun hideSoftKeyboard() {
        val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
        imm?.hideSoftInputFromWindow(lobbyEditText.windowToken, 0)
        lobbyEditText.clearFocus()
        applyImmersiveFullscreen()
    }

    @Suppress("DEPRECATION")
    private fun applyImmersiveFullscreen() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            window.setDecorFitsSystemWindows(false)
            window.insetsController?.let { controller ->
                controller.hide(WindowInsets.Type.statusBars() or WindowInsets.Type.navigationBars())
                controller.systemBarsBehavior =
                    WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            }
        } else {
            window.decorView.systemUiVisibility = (
                View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                    or View.SYSTEM_UI_FLAG_FULLSCREEN
                    or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                    or View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    or View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                    or View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                )
        }
    }

    private fun mapAndroidKeyCode(keyCode: Int): Int = when (keyCode) {
        KeyEvent.KEYCODE_W -> NativeBridge.KEY_W
        KeyEvent.KEYCODE_A -> NativeBridge.KEY_A
        KeyEvent.KEYCODE_S -> NativeBridge.KEY_S
        KeyEvent.KEYCODE_D -> NativeBridge.KEY_D
        KeyEvent.KEYCODE_Q -> NativeBridge.KEY_Q
        KeyEvent.KEYCODE_E -> NativeBridge.KEY_E
        KeyEvent.KEYCODE_R -> NativeBridge.KEY_R
        KeyEvent.KEYCODE_V -> NativeBridge.KEY_V
        KeyEvent.KEYCODE_C -> NativeBridge.KEY_C
        KeyEvent.KEYCODE_G -> NativeBridge.KEY_G
        KeyEvent.KEYCODE_SPACE -> NativeBridge.KEY_SPACE
        KeyEvent.KEYCODE_SHIFT_LEFT, KeyEvent.KEYCODE_SHIFT_RIGHT -> NativeBridge.KEY_SHIFT
        KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_CTRL_RIGHT -> NativeBridge.KEY_CTRL
        KeyEvent.KEYCODE_TAB -> NativeBridge.KEY_TAB
        KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> NativeBridge.KEY_ENTER
        KeyEvent.KEYCODE_ESCAPE -> NativeBridge.KEY_ESCAPE
        KeyEvent.KEYCODE_F3 -> NativeBridge.KEY_F3
        KeyEvent.KEYCODE_1 -> NativeBridge.KEY_1
        KeyEvent.KEYCODE_2 -> NativeBridge.KEY_2
        KeyEvent.KEYCODE_3 -> NativeBridge.KEY_3
        KeyEvent.KEYCODE_4 -> NativeBridge.KEY_4
        KeyEvent.KEYCODE_DPAD_LEFT -> NativeBridge.KEY_LEFT
        KeyEvent.KEYCODE_DPAD_RIGHT -> NativeBridge.KEY_RIGHT
        KeyEvent.KEYCODE_DPAD_UP -> NativeBridge.KEY_UP
        KeyEvent.KEYCODE_DPAD_DOWN -> NativeBridge.KEY_DOWN
        KeyEvent.KEYCODE_F -> NativeBridge.KEY_F
        KeyEvent.KEYCODE_I -> NativeBridge.KEY_I
        KeyEvent.KEYCODE_J -> NativeBridge.KEY_J
        KeyEvent.KEYCODE_K -> NativeBridge.KEY_K
        KeyEvent.KEYCODE_L -> NativeBridge.KEY_L
        KeyEvent.KEYCODE_Z -> NativeBridge.KEY_Z
        KeyEvent.KEYCODE_ALT_LEFT, KeyEvent.KEYCODE_ALT_RIGHT -> NativeBridge.KEY_ALT
        KeyEvent.KEYCODE_LEFT_BRACKET -> NativeBridge.KEY_BRACKET_LEFT
        KeyEvent.KEYCODE_RIGHT_BRACKET -> NativeBridge.KEY_BRACKET_RIGHT
        KeyEvent.KEYCODE_T -> NativeBridge.KEY_T
        KeyEvent.KEYCODE_P -> NativeBridge.KEY_P
        KeyEvent.KEYCODE_N -> NativeBridge.KEY_N
        KeyEvent.KEYCODE_B -> NativeBridge.KEY_B
        KeyEvent.KEYCODE_M -> NativeBridge.KEY_M
        KeyEvent.KEYCODE_5 -> NativeBridge.KEY_5
        KeyEvent.KEYCODE_6 -> NativeBridge.KEY_6
        KeyEvent.KEYCODE_H -> NativeBridge.KEY_H
        KeyEvent.KEYCODE_X -> NativeBridge.KEY_X
        else -> -1
    }
}
