package dev.aldis.topcontrol.ui

import dev.aldis.topcontrol.ffi.DecodeMode
import dev.aldis.topcontrol.ffi.Input
import dev.aldis.topcontrol.ffi.Output
import dev.aldis.topcontrol.ffi.PeqPreset
import dev.aldis.topcontrol.ffi.VolumeLimit
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.VolumeOutcome
import dev.aldis.topcontrol.session.Note
import dev.aldis.topcontrol.session.Phase
import dev.aldis.topcontrol.session.SessionView
import dev.aldis.topcontrol.session.SettingRequest
import dev.aldis.topcontrol.session.state
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private val LIMITS = VolumeLimits(floorDb = -60.0, ceilingDb = -20.0)

private fun connected(
    db: Double = -30.0,
    muted: Boolean = false,
    powered: Boolean = true,
    mode: DecodeMode = DecodeMode.Preamp,
) = SessionView(Phase.CONNECTED, device = state(db).copy(muted = muted, powered = powered, decodeMode = mode))

class StatusTest {
    /** Each session phase reads as its own status. */
    @Test
    fun phasesMapToStatuses() {
        assertEquals(Status.NO_DEVICE, statusOf(SessionView(Phase.NO_DEVICE)))
        assertEquals(Status.NEEDS_PERMISSION, statusOf(SessionView(Phase.NEEDS_PERMISSION)))
        assertEquals(Status.CONNECTING, statusOf(SessionView(Phase.CONNECTING)))
        assertEquals(Status.DISCONNECTED, statusOf(SessionView(Phase.DISCONNECTED)))
        assertEquals(Status.CONNECTED, statusOf(connected()))
    }

    /** A connected DAC that is powered off is in standby, not "connected". */
    @Test
    fun poweredOffIsStandby() {
        assertEquals(Status.STANDBY, statusOf(connected(powered = false)))
    }
}

class EnabledTest {
    /** A live DAC: everything responds, and Connect has nothing to do. */
    @Test
    fun connectedEnablesTheControls() {
        assertEquals(Enabled(connect = false, volume = true, mute = true, power = true, choices = true), enabledFor(connected()))
    }

    /** In standby only Wake works. */
    @Test
    fun standbyEnablesOnlyWake() {
        assertEquals(
            Enabled(connect = false, volume = false, mute = false, power = true, choices = false),
            enabledFor(connected(powered = false)),
        )
    }

    /** DAC mode fixes the level: the volume controls stop, the rest stay. */
    @Test
    fun dacModeDisablesOnlyTheVolume() {
        assertEquals(
            Enabled(connect = false, volume = false, mute = true, power = true, choices = true),
            enabledFor(connected(mode = DecodeMode.Dac)),
        )
    }

    /** With no session nothing but Connect can respond, and Connect only where it can help. */
    @Test
    fun withoutASessionOnlyConnectMayBeEnabled() {
        val none = Enabled(connect = false, volume = false, mute = false, power = false, choices = false)
        assertEquals(none, enabledFor(SessionView(Phase.NO_DEVICE)))
        assertEquals(none, enabledFor(SessionView(Phase.CONNECTING)))
        assertEquals(none.copy(connect = true), enabledFor(SessionView(Phase.NEEDS_PERMISSION)))
        assertEquals(none.copy(connect = true), enabledFor(SessionView(Phase.DISCONNECTED)))
    }
}

class VolumeReadoutTest {
    /** Above the ceiling, the number is a warning and the line says so. */
    @Test
    fun aboveTheCeilingIsAWarning() {
        val r = volumeReadout(connected(-19.5), LIMITS, null)
        assertTrue(r.outside)
        assertEquals(VolumeHint.OUTSIDE_LIMITS, r.hint)
        assertTrue(r.hintIsWarning)
    }

    /** Below the floor is outside too. */
    @Test
    fun belowTheFloorIsAWarning() {
        assertTrue(volumeReadout(connected(-60.5), LIMITS, null).outside)
    }

    /** Exactly at a marker is inside; so is the volume between them. */
    @Test
    fun atTheMarkersIsFine() {
        for (db in listOf(-60.0, -40.0, -20.0)) {
            val r = volumeReadout(connected(db), LIMITS, null)
            assertFalse("$db", r.outside)
            assertEquals(VolumeHint.NONE, r.hint)
        }
    }

    /** Within a hundredth of a decibel of a marker still reads as inside, as on the desktop. */
    @Test
    fun theToleranceIsAHundredthOfADecibel() {
        assertFalse(isOutsideLimits(-19.995, LIMITS))
        assertFalse(isOutsideLimits(-60.005, LIMITS))
        assertTrue(isOutsideLimits(-19.98, LIMITS))
        assertTrue(isOutsideLimits(-60.02, LIMITS))
    }

    /** The shown level, not the DAC's, decides while the thumb is being dragged. */
    @Test
    fun theShownLevelReplacesTheDacsOwn() {
        val r = volumeReadout(connected(-30.0), LIMITS, shownDb = -10.0)
        assertEquals(-10.0, r.db!!, 0.0)
        assertTrue(r.outside)
    }

    /** Standby is said before mute, mute before outside, outside before DAC mode. */
    @Test
    fun hintsComeInPriorityOrder() {
        assertEquals(VolumeHint.STANDBY, volumeReadout(connected(-10.0, muted = true, powered = false), LIMITS, null).hint)
        assertEquals(VolumeHint.MUTED, volumeReadout(connected(-10.0, muted = true), LIMITS, null).hint)
        assertEquals(VolumeHint.OUTSIDE_LIMITS, volumeReadout(connected(-10.0, mode = DecodeMode.Dac), LIMITS, null).hint)
        assertEquals(VolumeHint.FIXED_LEVEL, volumeReadout(connected(-30.0, mode = DecodeMode.Dac), LIMITS, null).hint)
    }

    /** Muted and standby are warnings on the line but don't color the number. */
    @Test
    fun mutedWarnsOnTheLineOnly() {
        val r = volumeReadout(connected(-30.0, muted = true), LIMITS, null)
        assertTrue(r.hintIsWarning)
        assertFalse(r.outside)
    }

    /** With no DAC there is no level to judge. */
    @Test
    fun noDeviceHasNoLevel() {
        val r = volumeReadout(SessionView(Phase.DISCONNECTED), LIMITS, shownDb = -10.0)
        assertNull(r.db)
        assertFalse(r.outside)
        assertEquals(VolumeHint.NOT_CONNECTED, r.hint)
    }
}

class PendingVolumeTest {
    /** Until the session reports an outcome, the requested level stays on screen. */
    @Test
    fun theRequestShowsUntilAnOutcomeArrives() {
        val pending = requestVolume(-25.0, noteSeq = 4)
        assertEquals(-25.0, shownVolume(pending, noteSeq = 4)!!, 0.0)
    }

    /** Once a new note arrives (even a refusal) the DAC's own level shows again. */
    @Test
    fun aNewNoteEndsTheRequest() {
        assertNull(shownVolume(requestVolume(-25.0, noteSeq = 4), noteSeq = 5))
    }

    /**
     * Two releases before any answer: the session sends only the newest,
     * so one note answers both, and the DAC's level shows after it.
     */
    @Test
    fun oneNoteAnswersRequestsTheSessionMerged() {
        val second = requestVolume(-22.0, noteSeq = 4)
        assertEquals(-22.0, shownVolume(second, noteSeq = 4)!!, 0.0)
        assertNull(shownVolume(second, noteSeq = 5))
    }

    @Test
    fun noRequestShowsNothing() {
        assertNull(shownVolume(null, noteSeq = 4))
    }
}

class SnapTest {
    /** Above -50 dB the DAC moves in half decibels. */
    @Test
    fun halfDecibelsAboveMinusFifty() {
        assertEquals(-30.5, snapToScale(-30.4), 0.0)
        assertEquals(-30.0, snapToScale(-30.2), 0.0)
        assertEquals(-50.0, snapToScale(-50.2), 0.0)
    }

    /** Below -50 dB it moves in whole decibels. */
    @Test
    fun wholeDecibelsBelowMinusFifty() {
        assertEquals(-51.0, snapToScale(-50.6), 0.0)
        assertEquals(-70.0, snapToScale(-70.4), 0.0)
    }

    /** Values off the scale are held to it. */
    @Test
    fun heldToTheRange() {
        assertEquals(0.0, snapToScale(3.0), 0.0)
        assertEquals(-99.0, snapToScale(-120.0), 0.0)
    }
}

class OfferedOptionsTest {
    /** Bit n of the mask offers option n: here USB and coaxial, not optical or Bluetooth. */
    @Test
    fun maskedOutInputsAreNotShown() {
        assertEquals(listOf(Input.Usb, Input.Coaxial), offeredInputs(Input.Usb, 0b0101u))
    }

    /** An option the mask leaves out is still listed while the DAC is set to it, so the screen never hides the real setting. */
    @Test
    fun theCurrentInputIsAlwaysListed() {
        assertEquals(listOf(Input.Usb, Input.Bluetooth), offeredInputs(Input.Bluetooth, 0b0001u))
    }

    @Test
    fun outputsFollowTheirMaskToo() {
        assertEquals(listOf(Output.Rca, Output.Both), offeredOutputs(Output.Rca, 0b101u))
    }

    @Test
    fun allPresetsAreListed() {
        assertEquals(4, peqPresets(PeqPreset.Eq2).size)
    }

    /** A value this version doesn't know is the DAC's real setting, so it is listed after the known ones. */
    @Test
    fun anUnknownCurrentOptionIsListed() {
        assertEquals(listOf(Input.Usb, Input.Unknown(7)), offeredInputs(Input.Unknown(7), 0b0001u))
        assertEquals(listOf(Output.Rca, Output.Unknown(5)), offeredOutputs(Output.Unknown(5), 0b0001u))
        assertEquals(PeqPreset.Unknown(9), peqPresets(PeqPreset.Unknown(9)).last())
    }
}

class NoteMappingTest {
    /**
     * Volume outcomes don't show (the readout has the level); other outcomes
     * of what the user did are brief; the connection's story stays in the
     * status area.
     */
    @Test
    fun whereNotesShow() {
        for (limited in listOf(null, VolumeLimit.CEILING, VolumeLimit.FLOOR, VolumeLimit.JUMP)) {
            assertEquals(NoteSpot.NONE, noteSpot(Note.Stepped(VolumeOutcome(-30.0, true, limited))))
        }
        assertEquals(NoteSpot.BRIEF, noteSpot(Note.SettingApplied(SettingRequest.Mute(true), sent = true)))
        assertEquals(NoteSpot.BRIEF, noteSpot(Note.StepRefused("no")))
        assertEquals(NoteSpot.BRIEF, noteSpot(Note.StepFailed("no")))
        assertEquals(NoteSpot.STATUS, noteSpot(Note.ConnectFailed("no")))
        assertEquals(NoteSpot.STATUS, noteSpot(Note.Lost("no")))
        assertEquals(NoteSpot.STATUS, noteSpot(Note.Unplugged))
        assertEquals(NoteSpot.STATUS, noteSpot(Note.PermissionDenied))
        assertEquals(NoteSpot.STATUS, noteSpot(Note.ClosedWhenIdle))
    }

    /** Taking the ceiling from the current volume leaves the floor the user set. */
    @Test
    fun suggestedCeilingKeepsTheFloor() {
        assertEquals(VolumeLimits(-45.0, -10.0), withCeilingOf(VolumeLimits(-45.0, -20.0), VolumeLimits(-60.0, -10.0)))
    }

    /** A floor that would sit within 1 dB of the new ceiling, or above it, moves with it instead of being squeezed on save. */
    @Test
    fun suggestedCeilingMovesAFloorThatIsTooClose() {
        val suggested = VolumeLimits(-110.0, -70.0)
        // The DAC is below the user's floor: the floor would be above the ceiling.
        assertEquals(suggested, withCeilingOf(VolumeLimits(-60.0, -20.0), suggested))
        // Closer than 1 dB counts as too close; exactly 1 dB doesn't.
        assertEquals(suggested, withCeilingOf(VolumeLimits(-70.5, -20.0), suggested))
        assertEquals(VolumeLimits(-71.0, -70.0), withCeilingOf(VolumeLimits(-71.0, -20.0), suggested))
    }

    /** Taking the ceiling from the current volume leaves the user's jump limit as it is. */
    @Test
    fun suggestedCeilingKeepsTheJumpLimit() {
        val draft = VolumeLimits(-45.0, -20.0, jumpLimit = false, maxJumpDb = 3.0)
        val out = withCeilingOf(draft, VolumeLimits(-60.0, -10.0))
        assertEquals(VolumeLimits(-45.0, -10.0, jumpLimit = false, maxJumpDb = 3.0), out)
    }

    /** The jump limit field takes a number in range, with a comma or a point; anything else is refused. */
    @Test
    fun jumpNumbersOutsideTheRangeAreRefused() {
        val range = 1.0..30.0
        assertEquals(6.0, parseJumpDb("6", range))
        assertEquals(4.5, parseJumpDb(" 4.5 ", range))
        assertEquals(4.5, parseJumpDb("4,5", range))
        assertEquals(1.0, parseJumpDb("1", range))
        assertEquals(30.0, parseJumpDb("30", range))
        for (bad in listOf("", "0", "0.5", "30.5", "45", "-3", "abc", "NaN", "Infinity")) {
            assertNull(bad, parseJumpDb(bad, range))
        }
    }

    @Test
    fun jumpNumbersShowWithoutATrailingZero() {
        assertEquals("6", jumpDbText(6.0))
        assertEquals("4.5", jumpDbText(4.5))
    }

    /** A save that came back different says so. */
    @Test
    fun savedLimitsAreAdjustedWhenTheyDiffer() {
        assertEquals(LimitsSaved.AS_ASKED, limitsSavedAs(LIMITS, LIMITS))
        assertEquals(LimitsSaved.ADJUSTED, limitsSavedAs(VolumeLimits(-60.0, -20.2), VolumeLimits(-60.0, -20.0)))
    }
}
