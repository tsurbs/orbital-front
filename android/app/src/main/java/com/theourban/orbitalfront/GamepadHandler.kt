package com.theourban.orbitalfront

import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import kotlin.math.abs

/**
 * Hardware Xbox / PlayStation / USB / Bluetooth gamepad mapper matching `android/JNI_ABI.md` Section 6.
 *
 * Negates Android `AXIS_Y` and `AXIS_RZ`/`AXIS_RY` so `+1.0 = up`, `-1.0 = down`.
 */
class GamepadHandler(
    private val onGamepadActivity: () -> Unit,
) {
    @Volatile
    var activeDeviceId: Int = -1
        private set

    private var connected: Boolean = false
    private var lx: Float = 0f
    private var ly: Float = 0f
    private var rx: Float = 0f
    private var ry: Float = 0f
    private var lt: Float = 0f
    private var rt: Float = 0f
    private var buttonMask: Int = 0
    private var hatMask: Int = 0

    fun isGamepadDevice(device: InputDevice?): Boolean {
        if (device == null) return false
        val src = device.sources
        val hasGamepad = (src and InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
        val hasJoystick = (src and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
        return hasGamepad || hasJoystick
    }

    fun onGenericMotionEvent(event: MotionEvent): Boolean {
        if (event.action != MotionEvent.ACTION_MOVE) return false
        val device = event.device
        if (!isGamepadDevice(device)) return false

        connected = true
        markGamepadActive(event.deviceId)

        val rawLx = centeredAxis(event, device, MotionEvent.AXIS_X)
        val rawLy = centeredAxis(event, device, MotionEvent.AXIS_Y)
        val rawRx = firstAxis(event, device, MotionEvent.AXIS_Z, MotionEvent.AXIS_RX)
        val rawRy = firstAxis(event, device, MotionEvent.AXIS_RZ, MotionEvent.AXIS_RY)

        lx = rawLx.coerceIn(-1f, 1f)
        ly = (-rawLy).coerceIn(-1f, 1f)
        rx = rawRx.coerceIn(-1f, 1f)
        ry = (-rawRy).coerceIn(-1f, 1f)

        val lTrig = maxOf(
            event.getAxisValue(MotionEvent.AXIS_LTRIGGER),
            event.getAxisValue(MotionEvent.AXIS_BRAKE),
        ).coerceIn(0f, 1f)
        val rTrig = maxOf(
            event.getAxisValue(MotionEvent.AXIS_RTRIGGER),
            event.getAxisValue(MotionEvent.AXIS_GAS),
        ).coerceIn(0f, 1f)
        lt = if (lTrig > 0.03f) lTrig else 0f
        rt = if (rTrig > 0.03f) rTrig else 0f

        val hatX = event.getAxisValue(MotionEvent.AXIS_HAT_X)
        val hatY = event.getAxisValue(MotionEvent.AXIS_HAT_Y)
        var nextHat = 0
        if (hatY < -0.5f) nextHat = nextHat or (1 shl 8)
        if (hatY > 0.5f) nextHat = nextHat or (1 shl 9)
        if (hatX < -0.5f) nextHat = nextHat or (1 shl 10)
        if (hatX > 0.5f) nextHat = nextHat or (1 shl 11)
        hatMask = nextHat

        val hasActivity = abs(lx) > 0.15f || abs(ly) > 0.15f ||
            abs(rx) > 0.15f || abs(ry) > 0.15f ||
            lt > 0.1f || rt > 0.1f || hatMask != 0
        if (hasActivity) {
            onGamepadActivity()
        }

        pushState()
        return true
    }

    fun onKeyEvent(event: KeyEvent): Boolean {
        val device = event.device
        if (!isGamepadDevice(device)) return false
        val bit = keyCodeToBit(event.keyCode) ?: return false

        connected = true
        markGamepadActive(event.deviceId)

        val down = event.action == KeyEvent.ACTION_DOWN
        if (down) {
            buttonMask = buttonMask or (1 shl bit)
            onGamepadActivity()
        } else if (event.action == KeyEvent.ACTION_UP) {
            buttonMask = buttonMask and (1 shl bit).inv()
        } else {
            return false
        }

        pushState()
        return true
    }

    /**
     * Clears `activeDeviceId` when touch input resumes so haptics immediately route back to the
     * phone's built-in vibrator even if a Bluetooth controller remains paired nearby.
     */
    fun onTouchActivity() {
        activeDeviceId = -1
    }

    internal fun markGamepadActive(deviceId: Int) {
        activeDeviceId = deviceId
    }

    fun reset() {
        lx = 0f
        ly = 0f
        rx = 0f
        ry = 0f
        lt = 0f
        rt = 0f
        buttonMask = 0
        hatMask = 0
        if (connected) {
            pushState()
        }
    }

    private fun pushState() {
        NativeBridge.nativeGamepad(
            connected = connected,
            lx = lx,
            ly = ly,
            rx = rx,
            ry = ry,
            lt = lt,
            rt = rt,
            mask = buttonMask or hatMask,
        )
    }

    private fun firstAxis(
        event: MotionEvent,
        device: InputDevice?,
        primary: Int,
        fallback: Int,
    ): Float {
        val a = centeredAxis(event, device, primary)
        if (abs(a) > 0.001f) return a
        return centeredAxis(event, device, fallback)
    }

    private fun centeredAxis(event: MotionEvent, device: InputDevice?, axis: Int): Float {
        val range = device?.getMotionRange(axis, event.source)
        val value = event.getAxisValue(axis)
        val flat = maxOf(range?.flat ?: 0.05f, 0.04f)
        return if (abs(value) > flat) value else 0f
    }

    companion object {
        internal fun keyCodeToBit(keyCode: Int): Int? = when (keyCode) {
            KeyEvent.KEYCODE_BUTTON_A -> 0
            KeyEvent.KEYCODE_BUTTON_B -> 1
            KeyEvent.KEYCODE_BUTTON_X -> 2
            KeyEvent.KEYCODE_BUTTON_Y -> 3
            KeyEvent.KEYCODE_BUTTON_L1 -> 4
            KeyEvent.KEYCODE_BUTTON_R1 -> 5
            KeyEvent.KEYCODE_BUTTON_THUMBL -> 6
            KeyEvent.KEYCODE_BUTTON_THUMBR -> 7
            KeyEvent.KEYCODE_DPAD_UP -> 8
            KeyEvent.KEYCODE_DPAD_DOWN -> 9
            KeyEvent.KEYCODE_DPAD_LEFT -> 10
            KeyEvent.KEYCODE_DPAD_RIGHT -> 11
            KeyEvent.KEYCODE_BUTTON_START -> 12
            KeyEvent.KEYCODE_BUTTON_SELECT, KeyEvent.KEYCODE_BACK -> 13
            else -> null
        }
    }
}
