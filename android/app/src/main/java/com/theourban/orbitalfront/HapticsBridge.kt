package com.theourban.orbitalfront

import android.content.Context
import android.os.Build
import android.os.CombinedVibration
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.view.InputDevice

/**
 * Unpacks 32-bit rumble cues from `NativeBridge.nativeTakeHaptic()` (`JNI_ABI.md` Section 7,
 * PRD 062 `cueTag` 1..=22) and drives connected gamepad vibrators (dual-motor on API 31+) or
 * Android device vibration (API 26+).
 *
 * Signature high-impact cues use crisp multi-beat `VibrationEffect.createWaveform(...)` patterns,
 * while rapid combat ticks use ultra-snappy `VibrationEffect.createOneShot(...)`.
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

    data class WaveformSpec(
        val timings: LongArray,
        val amplitudes: IntArray,
    )

    fun trigger(packed: Int, activeGamepadDeviceId: Int) {
        val cue = unpack(packed) ?: return
        runCatching {
            if (activeGamepadDeviceId >= 0 && tryVibrateGamepad(activeGamepadDeviceId, cue)) {
                return
            }
            val vib = systemVibrator ?: return
            if (!vib.hasVibrator()) return
            vib.vibrate(buildVibrationEffect(cue, cue.peakAmplitude, vib.hasAmplitudeControl()))
        }
    }

    private fun buildVibrationEffect(
        cue: HapticCue,
        amplitude: Int,
        hasAmplitudeControl: Boolean,
    ): VibrationEffect {
        val clampedAmp = amplitude.coerceIn(1, 255)
        val waveform = buildWaveform(cue.cueTag, clampedAmp, hasAmplitudeControl)
        return if (waveform != null) {
            VibrationEffect.createWaveform(waveform.timings, waveform.amplitudes, -1)
        } else {
            val oneShotAmp = if (hasAmplitudeControl) clampedAmp else VibrationEffect.DEFAULT_AMPLITUDE
            VibrationEffect.createOneShot(cue.durationMs, oneShotAmp)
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
                val ampCtrl0 = mgr.getVibrator(ids[0]).hasAmplitudeControl()
                val ampCtrl1 = mgr.getVibrator(ids[1]).hasAmplitudeControl()
                if (amp0 > 0) {
                    parallel.addVibrator(ids[0], buildVibrationEffect(cue, amp0, ampCtrl0))
                }
                if (amp1 > 0) {
                    parallel.addVibrator(ids[1], buildVibrationEffect(cue, amp1, ampCtrl1))
                }
                if (amp0 == 0 && amp1 == 0) {
                    parallel.addVibrator(
                        ids[0],
                        buildVibrationEffect(cue, cue.peakAmplitude, ampCtrl0),
                    )
                }
                mgr.vibrate(parallel.combine())
                return true
            }
            val single = mgr.defaultVibrator
            if (single.hasVibrator()) {
                single.vibrate(
                    buildVibrationEffect(cue, cue.peakAmplitude, single.hasAmplitudeControl()),
                )
                return true
            }
            return false
        } else {
            @Suppress("DEPRECATION")
            val vib = device.vibrator
            if (vib.hasVibrator()) {
                vib.vibrate(buildVibrationEffect(cue, cue.peakAmplitude, vib.hasAmplitudeControl()))
                return true
            }
            return false
        }
    }

    companion object {
        internal const val MAX_CUE_TAG = 22

        internal const val CUE_KILL_CONFIRM = 1
        internal const val CUE_SHIELD_BREAK = 2
        internal const val CUE_CP_CAPTURE = 3
        internal const val CUE_HEADSHOT_CONFIRM = 15
        internal const val CUE_SUBSYSTEM_DESTROY = 21
        internal const val CUE_PLAYER_ELIMINATED = 22

        private fun scaleAmp(base: Int, num: Int, den: Int): Int =
            ((base.coerceIn(1, 255) * num) / den).coerceIn(1, 255)

        internal fun unpack(packed: Int): HapticCue? {
            if (packed == 0) return null
            val cueTag = (packed ushr 24) and 0xFF
            if (cueTag < 1 || cueTag > MAX_CUE_TAG) return null
            val durationMs = (packed and 0xFF).coerceIn(1, 255).toLong()
            val strong = (packed ushr 8) and 0xFF
            val weak = (packed ushr 16) and 0xFF
            return HapticCue(
                durationMs = durationMs,
                strong = strong,
                weak = weak,
                cueTag = cueTag,
            )
        }

        /**
         * Returns a crisp multi-beat waveform for signature high-impact cues, or `null` for
         * rapid single-pulse cues routed to `VibrationEffect.createOneShot`.
         * When `hasAmplitudeControl` is `false`, ON beats use `VibrationEffect.DEFAULT_AMPLITUDE`.
         */
        internal fun buildWaveform(
            cueTag: Int,
            amplitude: Int,
            hasAmplitudeControl: Boolean = true,
        ): WaveformSpec? {
            val a = amplitude.coerceIn(1, 255)
            val beat: (Int) -> Int = { amp ->
                if (hasAmplitudeControl) amp else VibrationEffect.DEFAULT_AMPLITUDE
            }
            return when (cueTag) {
                CUE_KILL_CONFIRM -> WaveformSpec(
                    timings = longArrayOf(38L, 28L, 52L),
                    amplitudes = intArrayOf(beat(a), 0, beat(scaleAmp(a, 85, 100))),
                )
                CUE_SHIELD_BREAK -> WaveformSpec(
                    timings = longArrayOf(42L, 24L, 78L),
                    amplitudes = intArrayOf(beat(a), 0, beat(scaleAmp(a, 80, 100))),
                )
                CUE_CP_CAPTURE -> WaveformSpec(
                    timings = longArrayOf(34L, 34L, 66L),
                    amplitudes = intArrayOf(beat(scaleAmp(a, 78, 100)), 0, beat(a)),
                )
                CUE_HEADSHOT_CONFIRM -> WaveformSpec(
                    timings = longArrayOf(22L, 18L, 28L),
                    amplitudes = intArrayOf(beat(a), 0, beat(scaleAmp(a, 82, 100))),
                )
                CUE_SUBSYSTEM_DESTROY -> WaveformSpec(
                    timings = longArrayOf(85L, 32L, 105L),
                    amplitudes = intArrayOf(beat(a), 0, beat(scaleAmp(a, 88, 100))),
                )
                CUE_PLAYER_ELIMINATED -> WaveformSpec(
                    timings = longArrayOf(90L, 28L, 75L),
                    amplitudes = intArrayOf(beat(a), 0, beat(scaleAmp(a, 55, 100))),
                )
                else -> null
            }
        }
    }
}
