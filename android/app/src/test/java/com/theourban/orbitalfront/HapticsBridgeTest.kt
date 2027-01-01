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
    fun phoneAmplitude_remapsFullRangeOntoPerceptibleFloor125To255() {
        assertEquals(HapticsBridge.PHONE_MIN_AMPLITUDE, HapticsBridge.phoneAmplitude(0))
        assertEquals(HapticsBridge.PHONE_MIN_AMPLITUDE, HapticsBridge.phoneAmplitude(1))
        assertEquals(255, HapticsBridge.phoneAmplitude(255))
        assertEquals(255, HapticsBridge.phoneAmplitude(400))

        // Typical subtle controller cues (UiSelect=46, JetpackPulse=56, PrimaryShot=71, HitConfirm=76)
        // must be lifted well above smartphone LRA perceptual floor (>= 125) and stay monotonic.
        val samples = listOf(1, 46, 56, 71, 76, 128, 200, 255)
        var prev = 0
        for (raw in samples) {
            val mapped = HapticsBridge.phoneAmplitude(raw)
            assertTrue("raw=$raw mapped=$mapped must be in 125..255", mapped in 125..255)
            assertTrue("phoneAmplitude must be non-decreasing ($prev -> $mapped)", mapped >= prev)
            prev = mapped
        }
        assertTrue(HapticsBridge.phoneAmplitude(46) >= 145)
        assertTrue(HapticsBridge.phoneAmplitude(71) >= 160)
        assertTrue(HapticsBridge.phoneAmplitude(76) >= 163)
    }

    @Test
    fun phoneDurationMs_enforcesPerceptibleMinimum30Ms() {
        assertEquals(30L, HapticsBridge.phoneDurationMs(1L))
        assertEquals(30L, HapticsBridge.phoneDurationMs(22L))
        assertEquals(30L, HapticsBridge.phoneDurationMs(28L))
        assertEquals(30L, HapticsBridge.phoneDurationMs(30L))
        assertEquals(35L, HapticsBridge.phoneDurationMs(35L))
        assertEquals(110L, HapticsBridge.phoneDurationMs(110L))
        assertEquals(210L, HapticsBridge.phoneDurationMs(210L))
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

        // Verify exact raw gamepad HeadshotConfirm and SubsystemDestroy envelopes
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
    fun buildWaveform_forPhoneBoostsAmplitudesAndShortOnBeatsAndSupportsNoAmpControl() {
        val signatureTags = listOf(
            HapticsBridge.CUE_KILL_CONFIRM,
            HapticsBridge.CUE_SHIELD_BREAK,
            HapticsBridge.CUE_CP_CAPTURE,
            HapticsBridge.CUE_HEADSHOT_CONFIRM,
            HapticsBridge.CUE_SUBSYSTEM_DESTROY,
            HapticsBridge.CUE_PLAYER_ELIMINATED,
        )

        for (tag in signatureTags) {
            // Even with a very low raw amplitude, phone ON beats stay >= 125 and >= 26 ms
            val wf = HapticsBridge.buildWaveform(
                cueTag = tag,
                amplitude = 40,
                hasAmplitudeControl = true,
                forPhone = true,
            )!!
            assertTrue("tag=$tag beat 1 timing >= 26ms", wf.timings[0] >= 26L)
            assertTrue("tag=$tag beat 2 timing >= 26ms", wf.timings[2] >= 26L)
            assertTrue("tag=$tag beat 1 amp in 125..255", wf.amplitudes[0] in 125..255)
            assertEquals("tag=$tag pause gap amp must be 0", 0, wf.amplitudes[1])
            assertTrue("tag=$tag beat 2 amp in 125..255", wf.amplitudes[2] in 125..255)
        }

        // HeadshotConfirm first ON beat (22ms raw) must bump to 26ms on phone while keeping 18ms gap
        val hsPhone = HapticsBridge.buildWaveform(
            cueTag = HapticsBridge.CUE_HEADSHOT_CONFIRM,
            amplitude = 224,
            hasAmplitudeControl = true,
            forPhone = true,
        )!!
        assertArrayEquals(longArrayOf(26L, 18L, 28L), hsPhone.timings)
        val expectedBase = HapticsBridge.phoneAmplitude(224)
        assertEquals(expectedBase, hsPhone.amplitudes[0])
        assertEquals(0, hsPhone.amplitudes[1])
        assertEquals(((expectedBase * 82) / 100).coerceIn(125, 255), hsPhone.amplitudes[2])

        // Phone without amplitude control still bumps short ON beats and uses DEFAULT_AMPLITUDE (-1)
        val hsNoAmp = HapticsBridge.buildWaveform(
            cueTag = HapticsBridge.CUE_HEADSHOT_CONFIRM,
            amplitude = 224,
            hasAmplitudeControl = false,
            forPhone = true,
        )!!
        assertArrayEquals(longArrayOf(26L, 18L, 28L), hsNoAmp.timings)
        assertArrayEquals(intArrayOf(-1, 0, -1), hsNoAmp.amplitudes)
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
            assertNull(
                "rapid cue tag=$tag on phone must route to createOneShot",
                HapticsBridge.buildWaveform(tag, 180, hasAmplitudeControl = true, forPhone = true),
            )
        }
    }

    @Test
    fun gamepadHandler_onTouchActivityClearsActiveDeviceId() {
        val handler = GamepadHandler(onGamepadActivity = {})
        assertEquals(-1, handler.activeDeviceId)

        handler.markGamepadActive(17)
        assertEquals(17, handler.activeDeviceId)

        handler.onTouchActivity()
        assertEquals(-1, handler.activeDeviceId)

        // Subsequent gamepad activity restores routing to the gamepad
        handler.markGamepadActive(23)
        assertEquals(23, handler.activeDeviceId)
    }
}
