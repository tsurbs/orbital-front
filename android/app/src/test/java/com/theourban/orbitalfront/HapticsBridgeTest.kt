package com.theourban.orbitalfront

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class HapticsBridgeTest {

    @Test
    fun unpack_acceptsAll22CueTagsAndRejectsZeroOrOutOfRange() {
        assertNull(HapticsBridge.unpack(0))
        assertNull(HapticsBridge.unpack((23 shl 24) or (100 shl 8) or 40))
        assertNull(HapticsBridge.unpack((255 shl 24) or (100 shl 8) or 40))

        for (tag in 1..HapticsBridge.MAX_CUE_TAG) {
            val dur = 20 + tag * 5
            val strong = (tag * 11).coerceAtMost(255)
            val weak = (255 - tag * 8).coerceAtLeast(1)
            val packed = (tag shl 24) or (weak shl 16) or (strong shl 8) or dur
            val cue = HapticsBridge.unpack(packed)
            assertNotNull("tag=$tag must decode", cue)
            assertEquals(dur.toLong(), cue!!.durationMs)
            assertEquals(strong, cue.strong)
            assertEquals(weak, cue.weak)
            assertEquals(tag, cue.cueTag)
            assertEquals(maxOf(strong, weak).coerceIn(1, 255), cue.peakAmplitude)
        }
    }

    @Test
    fun buildWaveform_returnsMultiBeatPatternsForSignatureHighImpactCues() {
        val signatureTags = listOf(
            HapticsBridge.CUE_KILL_CONFIRM,
            HapticsBridge.CUE_SHIELD_BREAK,
            HapticsBridge.CUE_CP_CAPTURE,
            HapticsBridge.CUE_HEADSHOT_CONFIRM,
            HapticsBridge.CUE_SUBSYSTEM_DESTROY,
            HapticsBridge.CUE_PLAYER_ELIMINATED,
        )

        for (tag in signatureTags) {
            val wf = HapticsBridge.buildWaveform(tag, 200)
            assertNotNull("signature cue tag=$tag must produce a multi-beat waveform", wf)
            assertEquals(3, wf!!.timings.size)
            assertEquals(3, wf.amplitudes.size)
            assertTrue(wf.timings.all { it > 0L })
            assertTrue("beat 1 amplitude > 0", wf.amplitudes[0] in 1..255)
            assertEquals("pause gap amplitude must be 0", 0, wf.amplitudes[1])
            assertTrue("beat 2 amplitude > 0", wf.amplitudes[2] in 1..255)
        }

        // Verify exact HeadshotConfirm and SubsystemDestroy envelopes
        val hs = HapticsBridge.buildWaveform(HapticsBridge.CUE_HEADSHOT_CONFIRM, 224)!!
        assertArrayEquals(longArrayOf(22L, 18L, 28L), hs.timings)
        assertEquals(224, hs.amplitudes[0])
        assertEquals(0, hs.amplitudes[1])
        assertEquals((224 * 82) / 100, hs.amplitudes[2])

        val sub = HapticsBridge.buildWaveform(HapticsBridge.CUE_SUBSYSTEM_DESTROY, 255)!!
        assertArrayEquals(longArrayOf(85L, 32L, 105L), sub.timings)
        assertEquals(255, sub.amplitudes[0])
        assertEquals(0, sub.amplitudes[1])
        assertEquals((255 * 88) / 100, sub.amplitudes[2])

        // Devices without amplitude control substitute DEFAULT_AMPLITUDE (-1) on ON beats and 0 on pause
        val noAmp = HapticsBridge.buildWaveform(
            HapticsBridge.CUE_KILL_CONFIRM,
            200,
            hasAmplitudeControl = false,
        )!!
        assertArrayEquals(longArrayOf(38L, 28L, 52L), noAmp.timings)
        assertArrayEquals(intArrayOf(-1, 0, -1), noAmp.amplitudes)
    }

    @Test
    fun buildWaveform_returnsNullForRapidOneShotCombatCues() {
        val oneShotTags = listOf(
            4,  // VehicleBoard
            5,  // HeavyDamage
            6,  // HeavyShot
            7,  // TargetLock
            8,  // WeaponOverheat
            9,  // HardLanding
            10, // HitConfirm
            11, // UiSelect
            12, // PrimaryShot
            13, // VehicleFire
            14, // OrdnanceLaunch
            16, // LightDamage
            17, // ExplosionNear
            18, // DashBurst
            19, // JetpackPulse
            20, // AfterburnerPulse
        )
        for (tag in oneShotTags) {
            assertNull(
                "rapid cue tag=$tag must route to createOneShot",
                HapticsBridge.buildWaveform(tag, 180),
            )
        }
    }
}
