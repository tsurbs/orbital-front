package com.theourban.orbitalfront

import android.content.Context
import android.os.Build
import android.os.CombinedVibration
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.view.InputDevice

/**
 * Unpacks 32-bit rumble cues from `NativeBridge.nativeTakeHaptic()` (`JNI_ABI.md` Section 7)
 * and drives connected gamepad vibrators (dual-motor on API 31+) or device vibration fallback.
 */
class HapticsBridge(context: Context) {
    private val appContext: Context = context.applicationContext

    private val systemVibrator: Vibrator? = runCatching {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val mgr = appContext.getSystemService(Context.VIBRATOR_MANAGER_SERVICE) as? VibratorManager
            mgr?.defaultVibrator
        } else {
            @Suppress("DEPRECATION")
            appContext.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
        }
    }.getOrNull()

    data class HapticCue(
        val durationMs: Long,
        val strong: Int,
        val weak: Int,
        val cueTag: Int,
    ) {
        val peakAmplitude: Int get() = maxOf(strong, weak).coerceIn(1, 255)
    }

    fun trigger(packed: Int, activeGamepadDeviceId: Int) {
        val cue = unpack(packed) ?: return
        runCatching {
            if (activeGamepadDeviceId >= 0 && tryVibrateGamepad(activeGamepadDeviceId, cue)) {
                return
            }
            val vib = systemVibrator ?: return
            if (!vib.hasVibrator()) return
            val effect = VibrationEffect.createOneShot(cue.durationMs, cue.peakAmplitude)
            vib.vibrate(effect)
        }
    }

    private fun tryVibrateGamepad(deviceId: Int, cue: HapticCue): Boolean {
        val device = InputDevice.getDevice(deviceId) ?: return false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val mgr = device.vibratorManager
            val ids = mgr.vibratorIds
            if (ids.isEmpty()) return false
            if (ids.size >= 2) {
                val parallel = CombinedVibration.startParallel()
                val amp0 = cue.strong.coerceIn(0, 255)
                val amp1 = cue.weak.coerceIn(0, 255)
                if (amp0 > 0) {
                    parallel.addVibrator(ids[0], VibrationEffect.createOneShot(cue.durationMs, amp0))
                }
                if (amp1 > 0) {
                    parallel.addVibrator(ids[1], VibrationEffect.createOneShot(cue.durationMs, amp1))
                }
                if (amp0 == 0 && amp1 == 0) {
                    parallel.addVibrator(
                        ids[0],
                        VibrationEffect.createOneShot(cue.durationMs, cue.peakAmplitude),
                    )
                }
                mgr.vibrate(parallel.combine())
                return true
            }
            val single = mgr.defaultVibrator
            if (single.hasVibrator()) {
                single.vibrate(VibrationEffect.createOneShot(cue.durationMs, cue.peakAmplitude))
                return true
            }
            return false
        } else {
            @Suppress("DEPRECATION")
            val vib = device.vibrator
            if (vib.hasVibrator()) {
                vib.vibrate(VibrationEffect.createOneShot(cue.durationMs, cue.peakAmplitude))
                return true
            }
            return false
        }
    }

    companion object {
        internal fun unpack(packed: Int): HapticCue? {
            if (packed == 0) return null
            val durationMs = (packed and 0xFF).coerceIn(1, 255).toLong()
            val strong = (packed ushr 8) and 0xFF
            val weak = (packed ushr 16) and 0xFF
            val cueTag = (packed ushr 24) and 0xFF
            return HapticCue(
                durationMs = durationMs,
                strong = strong,
                weak = weak,
                cueTag = cueTag,
            )
        }
    }
}
