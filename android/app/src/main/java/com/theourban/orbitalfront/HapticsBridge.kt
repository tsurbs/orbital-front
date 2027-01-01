package com.theourban.orbitalfront

import android.content.Context
import android.media.AudioAttributes
import android.os.Build
import android.os.CombinedVibration
import android.os.VibrationAttributes
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.util.Log
import android.view.InputDevice

/**
 * Unpacks 32-bit rumble cues from `NativeBridge.nativeTakeHaptic()` (`JNI_ABI.md` Section 7,
 * PRD 062 `cueTag` 1..=22) and drives connected gamepad vibrators (dual-motor on API 31+) or
 * Android device vibration (API 26+).
 *
 * Uses `VibrationAttributes.USAGE_MEDIA` on Android 13+ (API 33+) and `AudioAttributes.USAGE_GAME`
 * on API 26-32 so game haptics are never silently dropped as `USAGE_UNKNOWN` in Silent/DND mode.
 * Applies a dedicated phone-LRA perceptual curve ONLY on the built-in phone vibrator while
 * keeping raw controller amplitudes and timings on external gamepads.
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

    private val mediaVibrationAttributes: VibrationAttributes? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            VibrationAttributes.Builder()
                .setUsage(VibrationAttributes.USAGE_MEDIA)
                .build()
        } else {
            null
        }

    private val gameAudioAttributes: AudioAttributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_GAME)
        .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
        .build()

    @Volatile
    private var loggedFirstTrigger: Boolean = false

    init {
        val hasVib = runCatching { systemVibrator?.hasVibrator() == true }.getOrDefault(false)
        val hasAmp = runCatching { systemVibrator?.hasAmplitudeControl() == true }.getOrDefault(false)
        Log.i(
            TAG,
            "HapticsBridge init: sdk=${Build.VERSION.SDK_INT}, hasVibrator=$hasVib, hasAmpControl=$hasAmp",
        )
    }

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
                logFirstTriggerIfNeeded(cue, target = "gamepad:$activeGamepadDeviceId")
                return
            }
            val vib = systemVibrator ?: return
            if (!vib.hasVibrator()) return
            val effect = buildVibrationEffect(
                cue = cue,
                amplitude = cue.peakAmplitude,
                hasAmplitudeControl = vib.hasAmplitudeControl(),
                forPhone = true,
            )
            vibrateWithAttributes(vib, effect)
            logFirstTriggerIfNeeded(cue, target = "phone")
        }.onFailure { err ->
            Log.w(TAG, "HapticsBridge.trigger failed (cueTag=${cue.cueTag}): ${err.message}", err)
        }
    }

    private fun logFirstTriggerIfNeeded(cue: HapticCue, target: String) {
        if (!loggedFirstTrigger) {
            loggedFirstTrigger = true
            Log.i(
                TAG,
                "HapticsBridge first trigger: target=$target, cueTag=${cue.cueTag}, " +
                    "durMs=${cue.durationMs}, peak=${cue.peakAmplitude}",
            )
        }
    }

    private fun vibrateWithAttributes(vib: Vibrator, effect: VibrationEffect) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            vib.vibrate(effect, mediaVibrationAttributes!!)
        } else {
            @Suppress("DEPRECATION")
            vib.vibrate(effect, gameAudioAttributes)
        }
    }

    private fun vibrateManagerWithAttributes(mgr: VibratorManager, combined: CombinedVibration) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            mgr.vibrate(combined, mediaVibrationAttributes!!)
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            mgr.vibrate(combined)
        }
    }

    private fun buildVibrationEffect(
        cue: HapticCue,
        amplitude: Int,
        hasAmplitudeControl: Boolean,
        forPhone: Boolean,
    ): VibrationEffect {
        val clampedAmp = amplitude.coerceIn(1, 255)
        val waveform = buildWaveform(cue.cueTag, clampedAmp, hasAmplitudeControl, forPhone)
        return if (waveform != null) {
            VibrationEffect.createWaveform(waveform.timings, waveform.amplitudes, -1)
        } else {
            val effAmp = if (forPhone) phoneAmplitude(clampedAmp) else clampedAmp
            val effDurationMs = if (forPhone) phoneDurationMs(cue.durationMs) else cue.durationMs
            val oneShotAmp = if (hasAmplitudeControl) effAmp else VibrationEffect.DEFAULT_AMPLITUDE
            VibrationEffect.createOneShot(effDurationMs, oneShotAmp)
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
                    parallel.addVibrator(
                        ids[0],
                        buildVibrationEffect(cue, amp0, ampCtrl0, forPhone = false),
                    )
                }
                if (amp1 > 0) {
                    parallel.addVibrator(
                        ids[1],
                        buildVibrationEffect(cue, amp1, ampCtrl1, forPhone = false),
                    )
                }
                if (amp0 == 0 && amp1 == 0) {
                    parallel.addVibrator(
                        ids[0],
                        buildVibrationEffect(cue, cue.peakAmplitude, ampCtrl0, forPhone = false),
                    )
                }
                vibrateManagerWithAttributes(mgr, parallel.combine())
                return true
            }
            val single = mgr.defaultVibrator
            if (single.hasVibrator()) {
                vibrateWithAttributes(
                    single,
                    buildVibrationEffect(
                        cue,
                        cue.peakAmplitude,
                        single.hasAmplitudeControl(),
                        forPhone = false,
                    ),
                )
                return true
            }
            return false
        } else {
            @Suppress("DEPRECATION")
            val vib = device.vibrator
            if (vib.hasVibrator()) {
                vibrateWithAttributes(
                    vib,
                    buildVibrationEffect(
                        cue,
                        cue.peakAmplitude,
                        vib.hasAmplitudeControl(),
                        forPhone = false,
                    ),
                )
                return true
            }
            return false
        }
    }

    companion object {
        private const val TAG = "OrbitalFront"

        internal const val MAX_CUE_TAG = 22
        internal const val PHONE_MIN_AMPLITUDE = 125
        internal const val PHONE_MIN_DURATION_MS = 30L
        internal const val PHONE_MIN_WAVEFORM_BEAT_MS = 26L

        internal const val CUE_KILL_CONFIRM = 1
        internal const val CUE_SHIELD_BREAK = 2
        internal const val CUE_CP_CAPTURE = 3
        internal const val CUE_HEADSHOT_CONFIRM = 15
        internal const val CUE_SUBSYSTEM_DESTROY = 21
        internal const val CUE_PLAYER_ELIMINATED = 22

        private fun scaleAmp(base: Int, num: Int, den: Int): Int =
            ((base.coerceIn(1, 255) * num) / den).coerceIn(1, 255)

        /**
         * Remaps raw `1..255` controller rumble amplitudes onto a crisp perceptible range
         * `125..255` for smartphone linear resonant actuators (LRAs).
         */
        internal fun phoneAmplitude(raw: Int): Int {
            val clamped = raw.coerceIn(1, 255)
            return (PHONE_MIN_AMPLITUDE + (clamped * (255 - PHONE_MIN_AMPLITUDE)) / 255)
                .coerceIn(PHONE_MIN_AMPLITUDE, 255)
        }

        /**
         * Enforces a perceptible minimum one-shot duration (`>= 30 ms`) on smartphone LRAs.
         */
        internal fun phoneDurationMs(durationMs: Long): Long =
            durationMs.coerceAtLeast(PHONE_MIN_DURATION_MS)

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
         *
         * When `forPhone` is `true`, ON-beat amplitudes are boosted through `phoneAmplitude`
         * (with a `125..255` perceptual floor) and short ON beats are bumped to `>= 26 ms` so
         * smartphone LRAs reliably spin up.
         * When `hasAmplitudeControl` is `false`, ON beats use `VibrationEffect.DEFAULT_AMPLITUDE`.
         */
        internal fun buildWaveform(
            cueTag: Int,
            amplitude: Int,
            hasAmplitudeControl: Boolean = true,
            forPhone: Boolean = false,
        ): WaveformSpec? {
            val a = if (forPhone) phoneAmplitude(amplitude) else amplitude.coerceIn(1, 255)
            val beat: (Int) -> Int = { amp ->
                if (hasAmplitudeControl) {
                    if (forPhone) amp.coerceIn(PHONE_MIN_AMPLITUDE, 255) else amp.coerceIn(1, 255)
                } else {
                    VibrationEffect.DEFAULT_AMPLITUDE
                }
            }
            val onMs: (Long) -> Long = { ms ->
                if (forPhone) ms.coerceAtLeast(PHONE_MIN_WAVEFORM_BEAT_MS) else ms
            }
            return when (cueTag) {
                CUE_KILL_CONFIRM -> WaveformSpec(
                    timings = longArrayOf(onMs(38L), 28L, onMs(52L)),
                    amplitudes = intArrayOf(beat(a), 0, beat(scaleAmp(a, 85, 100))),
                )
                CUE_SHIELD_BREAK -> WaveformSpec(
                    timings = longArrayOf(onMs(42L), 24L, onMs(78L)),
                    amplitudes = intArrayOf(beat(a), 0, beat(scaleAmp(a, 80, 100))),
                )
                CUE_CP_CAPTURE -> WaveformSpec(
                    timings = longArrayOf(onMs(34L), 34L, onMs(66L)),
                    amplitudes = intArrayOf(beat(scaleAmp(a, 78, 100)), 0, beat(a)),
                )
                CUE_HEADSHOT_CONFIRM -> WaveformSpec(
                    timings = longArrayOf(onMs(22L), 18L, onMs(28L)),
                    amplitudes = intArrayOf(beat(a), 0, beat(scaleAmp(a, 82, 100))),
                )
                CUE_SUBSYSTEM_DESTROY -> WaveformSpec(
                    timings = longArrayOf(onMs(85L), 32L, onMs(105L)),
                    amplitudes = intArrayOf(beat(a), 0, beat(scaleAmp(a, 88, 100))),
                )
                CUE_PLAYER_ELIMINATED -> WaveformSpec(
                    timings = longArrayOf(onMs(90L), 28L, onMs(75L)),
                    amplitudes = intArrayOf(beat(a), 0, beat(scaleAmp(a, 55, 100))),
                )
                else -> null
            }
        }
    }
}
