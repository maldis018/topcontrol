package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.ffi.VolumeOutcome
import dev.aldis.topcontrol.session.FakeScheduler
import dev.aldis.topcontrol.session.SessionOwner
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Media volume on a 0 to 16 scale, 2 dB per index below the top. [heldAt]
 * is where Android stops a raise; a held raise stays pending, as safe
 * volume keeps it, until another set replaces it.
 */
class FakeMediaVolume : MediaVolume {
    var ready = true
    var focused = true
    var onDac = true
    var fixed = false
    var level = 8
    val max = 16
    var heldAt: Int? = null
    var db: (Int) -> Double = { i -> (i - max) * 2.0 }
    var raises = 0
    var pendingRaise = false
    val sets = mutableListOf<Int>()

    override fun dacReady() = ready

    override fun routeIsDac() = ready && onDac

    override fun appFocused() = focused

    override fun isFixed() = fixed

    override fun index() = level

    override fun maxIndex() = max

    override fun dbAt(index: Int) = db(index)

    override fun setToMax() {
        raises++
        val held = heldAt
        level = held ?: max
        pendingRaise = held != null
    }

    override fun setIndex(index: Int) {
        sets += index
        level = index
        pendingRaise = false
    }
}

/** Keeps each lowering and restore until the test answers it, and records them. */
class FakeDac : DacVolume {
    val lowerings = mutableListOf<Double>()
    val restores = mutableListOf<Double>()
    var floor = -60.0
    private val pending = mutableListOf<(SessionOwner.Lowered?) -> Unit>()
    private val pendingRestores = mutableListOf<(VolumeOutcome?) -> Unit>()

    override fun lowerBy(db: Double, done: (SessionOwner.Lowered?) -> Unit) {
        lowerings += db
        pending += done
    }

    override fun setTo(db: Double, done: (VolumeOutcome?) -> Unit) {
        restores += db
        pendingRestores += done
    }

    override fun floorDb() = floor

    /** Answers the oldest lowering: the DAC went from [beforeDb] to [afterDb]. */
    fun answer(beforeDb: Double, afterDb: Double, sent: Boolean = true) =
        pending.removeAt(0)(SessionOwner.Lowered(beforeDb, VolumeOutcome(afterDb, sent, null)))

    fun fail() = pending.removeAt(0)(null)

    /** Answers the oldest restore: the write confirmed the DAC at [afterDb]. */
    fun answerRestore(afterDb: Double) = pendingRestores.removeAt(0)(VolumeOutcome(afterDb, true, null))

    /** The oldest restore made no write (a failed open, a refusal). */
    fun failRestore() = pendingRestores.removeAt(0)(null)
}

class MediaVolumeHoldTest {
    private val media = FakeMediaVolume()
    private val dac = FakeDac()
    private val scheduler = FakeScheduler()
    private val statuses = mutableListOf<HoldStatus>()
    private var belowFloor = 0
    private val hold = MediaVolumeHold(media, dac, scheduler, onBelowFloor = { belowFloor++ }) { statuses += it }

    /** The DAC is plugged in (attached and permitted), with media playing to it. */
    private fun attach() {
        media.ready = true
        hold.onAudioChanged()
    }

    private fun detach() {
        media.ready = false
        hold.onAudioChanged()
    }

    /** Media moves to another output (Bluetooth earbuds, say) and back, with the DAC still attached. */
    private fun routeRoundTrip() {
        media.onDac = false
        hold.onAudioChanged()
        media.onDac = true
        hold.onAudioChanged()
    }

    private fun answer(beforeDb: Double, afterDb: Double, sent: Boolean = true) {
        dac.answer(beforeDb, afterDb, sent)
        scheduler.drain()
    }

    /** Media volume is raised only after the DAC was lowered by the same number of dB, confirmed. */
    @Test
    fun raisesOnlyAfterAConfirmedLower() {
        attach()
        assertEquals(listOf(16.0), dac.lowerings)
        assertEquals(0, media.raises)
        assertEquals(HoldStatus.RAISING, hold.status)
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(1, media.raises)
        assertEquals(16, media.level)
        assertEquals(HoldStatus.AT_MAX, hold.status)
        assertTrue(dac.restores.isEmpty())
    }

    /** A lowering that failed leaves media volume alone. */
    @Test
    fun failedLowerDoesNotRaise() {
        attach()
        dac.fail()
        scheduler.drain()
        assertEquals(0, media.raises)
        assertEquals(HoldStatus.NOT_LOWERED, hold.status)
    }

    /** A lowering that covered less than the raise (the DAC hit its bottom, say) leaves media volume alone. */
    @Test
    fun lowerThatDoesNotCoverTheRaiseDoesNotRaise() {
        attach()
        answer(beforeDb = -30.0, afterDb = -45.5)
        assertEquals(0, media.raises)
        assertEquals(HoldStatus.NOT_LOWERED, hold.status)
    }

    /** A lowering that sent nothing leaves media volume alone, whatever volume it reports. */
    @Test
    fun lowerThatSentNothingDoesNotRaise() {
        attach()
        answer(beforeDb = -30.0, afterDb = -60.0, sent = false)
        assertEquals(0, media.raises)
    }

    /** A failed lowering isn't retried while the DAC stays attached, only after a re-plug. */
    @Test
    fun failedLowerWaitsForAReplug() {
        attach()
        dac.fail()
        scheduler.drain()
        hold.onAudioChanged()
        routeRoundTrip()
        assertEquals(1, dac.lowerings.size)
        detach()
        attach()
        assertEquals(2, dac.lowerings.size)
    }

    /** A Bluetooth round trip while the DAC stays attached doesn't undo a drop the user chose. */
    @Test
    fun routeRoundTripDoesNotTryAgain() {
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        media.level = 8
        hold.onAudioChanged()
        routeRoundTrip()
        assertEquals(1, dac.lowerings.size)
        assertEquals(HoldStatus.BELOW_MAX, hold.status)
    }

    /** Attached while media plays elsewhere, the one try waits until media comes to the DAC. */
    @Test
    fun tryWaitsForMediaToReachTheDac() {
        media.onDac = false
        attach()
        assertTrue(dac.lowerings.isEmpty())
        media.onDac = true
        hold.onAudioChanged()
        assertEquals(1, dac.lowerings.size)
    }

    /** Off the E50 II route (speaker, headphones, no permission, or can't tell) nothing is lowered or raised. */
    @Test
    fun offTheDacRouteNothingHappens() {
        media.onDac = false
        attach()
        hold.onAudioChanged()
        media.ready = false
        media.onDac = true
        hold.onAudioChanged()
        assertTrue(dac.lowerings.isEmpty())
        assertEquals(0, media.raises)
        assertEquals(HoldStatus.OFF_ROUTE, hold.status)
    }

    /** If the route leaves the E50 II while the DAC is being lowered, media volume isn't raised, the lowering is given back, and the user is told. */
    @Test
    fun routeChangeDuringTheLowerGivesItBack() {
        attach()
        media.onDac = false
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(0, media.raises)
        assertEquals(listOf(-30.0), dac.restores)
        assertEquals(HoldStatus.OFF_ROUTE, hold.status)
        assertTrue(HoldStatus.INTERRUPTED in statuses)
    }

    /** If media volume dropped while the DAC was being lowered, the raise isn't made and the lowering is given back. */
    @Test
    fun mediaDropDuringTheLowerGivesItBack() {
        attach()
        media.level = 4
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(0, media.raises)
        assertEquals(listOf(-30.0), dac.restores)
        assertEquals(HoldStatus.INTERRUPTED, hold.status)
        assertTrue(hold.status.gaveUp())
    }

    /** A raise Android holds part of the way is replaced at once by the index it got, so nothing stays pending. */
    @Test
    fun heldRaiseIsNotLeftPending() {
        media.heldAt = 12
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(HoldStatus.SYSTEM_HELD, hold.status)
        assertEquals(listOf(12), media.sets)
        assertFalse(media.pendingRaise)
    }

    /** A partly held raise turns the DAC back up only by what media volume didn't rise. */
    @Test
    fun partialRaiseRestoresTheUncoveredPart() {
        media.heldAt = 12
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        // Media rose 8 dB of the 16, so the DAC goes back up 8 dB: 8 dB under where it was.
        assertEquals(listOf(-38.0), dac.restores)
    }

    /**
     * A raise with no effect at all with the app in focus (a phone
     * refusing apps, or safe volume refusing outright): nothing left pending, the DAC back where
     * it was, the user told, and no lower and raise on later plug-ins.
     */
    @Test
    fun raiseWithNoEffectIsNotTriedAgain() {
        media.heldAt = 8
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(HoldStatus.UNSUPPORTED, hold.status)
        assertTrue(hold.status.gaveUp())
        assertFalse(media.pendingRaise)
        assertEquals(listOf(-30.0), dac.restores)
        detach()
        attach()
        assertEquals(1, dac.lowerings.size)
        assertEquals(HoldStatus.UNSUPPORTED, hold.status)
    }

    /**
     * A raise with no effect while the app lacked focus (OxygenOS under the
     * notification-permission dialog, or in the background): the DAC goes
     * back up, nobody is toasted, and the try is made once more when the
     * window gets focus.
     */
    @Test
    fun noEffectWithoutFocusRetriesOnFocus() {
        media.heldAt = 8
        media.focused = false
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(HoldStatus.NOT_FOCUSED, hold.status)
        assertFalse(hold.status.gaveUp())
        assertEquals(listOf(-30.0), dac.restores)
        hold.onAudioChanged()
        assertEquals(1, dac.lowerings.size)
        assertEquals(HoldStatus.NOT_FOCUSED, hold.status)
        media.heldAt = null
        media.focused = true
        hold.onFocusGained()
        assertEquals(2, dac.lowerings.size)
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(HoldStatus.AT_MAX, hold.status)
    }

    /** The retry on focus happens once: a later drop isn't fought when focus comes back again. */
    @Test
    fun focusRetryIsOnce() {
        media.heldAt = 8
        media.focused = false
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        media.heldAt = null
        hold.onFocusGained()
        answer(beforeDb = -30.0, afterDb = -46.0)
        media.level = 8
        hold.onAudioChanged()
        hold.onFocusGained()
        assertEquals(2, dac.lowerings.size)
        assertEquals(HoldStatus.BELOW_MAX, hold.status)
    }

    /** A retry that runs without focus again isn't repeated on later focus gains. */
    @Test
    fun retryThatLosesFocusAgainIsNotRepeated() {
        media.heldAt = 8
        media.focused = false
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        hold.onFocusGained()
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(HoldStatus.NOT_FOCUSED, hold.status)
        hold.onFocusGained()
        assertEquals(2, dac.lowerings.size)
    }

    /** Each attach gets its own focus retry, even after the last one's was used up. */
    @Test
    fun replugGetsItsOwnFocusRetry() {
        media.heldAt = 8
        media.focused = false
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        hold.onFocusGained()
        answer(beforeDb = -30.0, afterDb = -46.0)
        detach()
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        hold.onFocusGained()
        assertEquals(4, dac.lowerings.size)
    }

    /**
     * Focus while media plays elsewhere keeps the retry for later, and
     * media coming back to the DAC doesn't use it either: only a focus
     * gain with media on the DAC does.
     */
    @Test
    fun focusRetryWaitsForTheDacRoute() {
        media.heldAt = 8
        media.focused = false
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        media.onDac = false
        hold.onAudioChanged()
        hold.onFocusGained()
        media.onDac = true
        hold.onAudioChanged()
        assertEquals(1, dac.lowerings.size)
        hold.onFocusGained()
        assertEquals(2, dac.lowerings.size)
    }

    /** Focus with no failed try pending does nothing. */
    @Test
    fun focusAloneDoesNotTry() {
        media.level = 16
        attach()
        media.level = 8
        hold.onAudioChanged()
        hold.onFocusGained()
        assertTrue(dac.lowerings.isEmpty())
    }

    /** A retry waiting for focus ends with the attach; the next attach's own try settles it. */
    @Test
    fun focusRetryEndsWithTheAttach() {
        media.heldAt = 8
        media.focused = false
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        detach()
        media.heldAt = null
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        media.level = 8
        hold.onAudioChanged()
        hold.onFocusGained()
        assertEquals(2, dac.lowerings.size)
    }

    /** A raise that leaves the DAC below the floor (the level kept the same) is kept, and the user is told. */
    @Test
    fun raiseThatLeavesTheDacBelowTheFloorIsTold() {
        attach()
        answer(beforeDb = -47.0, afterDb = -63.0)
        assertEquals(HoldStatus.AT_MAX, hold.status)
        assertTrue(dac.restores.isEmpty())
        assertEquals(1, belowFloor)
    }

    /** A raise that leaves the DAC at or above the floor says nothing about it. */
    @Test
    fun raiseAboveTheFloorSaysNothing() {
        attach()
        answer(beforeDb = -44.0, afterDb = -60.0)
        assertEquals(HoldStatus.AT_MAX, hold.status)
        assertEquals(0, belowFloor)
    }

    /** A held raise whose restore would land under the floor leaves the DAC there, and the user is told. */
    @Test
    fun skippedRestoreUnderTheFloorIsTold() {
        media.heldAt = 12
        attach()
        answer(beforeDb = -60.0, afterDb = -76.0)
        assertTrue(dac.restores.isEmpty())
        assertEquals(1, belowFloor)
    }

    /** A restore confirmed at the floor says nothing about it. */
    @Test
    fun restoreToTheFloorSaysNothing() {
        media.heldAt = 12
        attach()
        answer(beforeDb = -52.0, afterDb = -68.0)
        assertEquals(listOf(-60.0), dac.restores)
        dac.answerRestore(-60.0)
        scheduler.drain()
        assertEquals(0, belowFloor)
    }

    /**
     * A restore the jump guard stops short of its target, under the floor,
     * is told by where the DAC ended (on the main thread), not by the
     * target: plugged in unfocused at -55 dB, lowered 16 dB to -71, turned
     * back up only to -65.
     */
    @Test
    fun restoreStoppedShortUnderTheFloorIsTold() {
        media.heldAt = 8
        media.focused = false
        attach()
        answer(beforeDb = -55.0, afterDb = -71.0)
        assertEquals(HoldStatus.NOT_FOCUSED, hold.status)
        assertEquals(listOf(-55.0), dac.restores)
        dac.answerRestore(-65.0)
        assertEquals(0, belowFloor)
        scheduler.drain()
        assertEquals(1, belowFloor)
    }

    /** An interrupted lowering whose restore the jump guard stops under the floor is told too. */
    @Test
    fun interruptedRestoreStoppedShortIsTold() {
        attach()
        media.onDac = false
        answer(beforeDb = -55.0, afterDb = -71.0)
        assertEquals(listOf(-55.0), dac.restores)
        dac.answerRestore(-65.0)
        scheduler.drain()
        assertEquals(1, belowFloor)
    }

    /** A restore that made no write leaves the DAC somewhere unknown, maybe under the floor, so the user is told. */
    @Test
    fun failedRestoreIsTold() {
        media.heldAt = 12
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(listOf(-38.0), dac.restores)
        dac.failRestore()
        scheduler.drain()
        assertEquals(1, belowFloor)
    }

    /** An interrupted lowering whose restore would land under the floor tells the user too. */
    @Test
    fun interruptedUnderTheFloorIsTold() {
        attach()
        media.onDac = false
        answer(beforeDb = -61.0, afterDb = -77.0)
        assertTrue(dac.restores.isEmpty())
        assertEquals(1, belowFloor)
    }

    /** A restore that would land under the floor is skipped, since setVolumeDb would go to the floor (louder) instead. */
    @Test
    fun restoreUnderTheFloorIsSkipped() {
        media.heldAt = 8
        attach()
        answer(beforeDb = -70.0, afterDb = -86.0)
        assertTrue(dac.restores.isEmpty())
    }

    /** Android holding the raise is accepted: no further tries while the DAC stays attached. */
    @Test
    fun systemHoldIsNotRetried() {
        media.heldAt = 10
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        hold.onAudioChanged()
        assertEquals(HoldStatus.SYSTEM_HELD, hold.status)
        assertEquals(1, dac.lowerings.size)
        assertEquals(1, media.raises)
    }

    /** A re-plug gets its own try. */
    @Test
    fun replugTriesAgain() {
        media.heldAt = 10
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        detach()
        attach()
        assertEquals(2, dac.lowerings.size)
    }

    /** A drop below the maximum later in the attach isn't fought; it's only shown. */
    @Test
    fun laterDropIsNotFought() {
        media.level = 16
        attach()
        assertEquals(HoldStatus.AT_MAX, hold.status)
        media.level = 12
        hold.onAudioChanged()
        assertEquals(HoldStatus.BELOW_MAX, hold.status)
        assertTrue(dac.lowerings.isEmpty())
    }

    /** No usable dB figure for the raise (muted, unknown, or no gain) means no lowering and no raise. */
    @Test
    fun unmeasurableRaiseIsLeftAlone() {
        for (bad in listOf(Double.NEGATIVE_INFINITY, Double.NaN, 0.0)) {
            media.db = { i -> if (i == media.level && bad != 0.0) bad else 0.0 }
            detach()
            attach()
            assertEquals(HoldStatus.UNMEASURED, hold.status)
        }
        assertTrue(dac.lowerings.isEmpty())
        assertEquals(0, media.raises)
    }

    /** A fixed volume is reported and left alone. */
    @Test
    fun fixedVolumeIsLeftAlone() {
        media.fixed = true
        attach()
        assertTrue(dac.lowerings.isEmpty())
        assertEquals(HoldStatus.FIXED, hold.status)
    }

    /** A re-plug while a lowering is running takes that lowering as its try, so a later drop isn't fought. */
    @Test
    fun oneLowerAtATime() {
        attach()
        detach()
        attach()
        assertEquals(HoldStatus.RAISING, hold.status)
        answer(beforeDb = -30.0, afterDb = -46.0)
        media.level = 8
        hold.onAudioChanged()
        assertEquals(1, dac.lowerings.size)
        assertEquals(HoldStatus.BELOW_MAX, hold.status)
    }

    /** Each status is reported once, as it changes. */
    @Test
    fun statusChangesAreReported() {
        attach()
        answer(beforeDb = -30.0, afterDb = -46.0)
        hold.onAudioChanged()
        assertEquals(listOf(HoldStatus.BELOW_MAX, HoldStatus.RAISING, HoldStatus.AT_MAX), statuses)
    }
}

class HoldStatusTest {
    /** Only the hold giving up is told as it happens; the passing states of every raise stay quiet. */
    @Test
    fun onlyGivingUpIsToldAtOnce() {
        val told = HoldStatus.entries.filter { it.gaveUp() }.toSet()
        assertEquals(
            setOf(HoldStatus.SYSTEM_HELD, HoldStatus.UNSUPPORTED, HoldStatus.NOT_LOWERED, HoldStatus.INTERRUPTED, HoldStatus.UNMEASURED),
            told,
        )
    }

    /** Every state the hold can stop in below the maximum has a message for the help text. */
    @Test
    fun everyStateBelowTheMaximumIsExplained() {
        for (s in HoldStatus.entries.filter { it.gaveUp() } + HoldStatus.BELOW_MAX + HoldStatus.NOT_FOCUSED) {
            assertTrue(s.name, holdMessage(s) != null)
        }
    }
}
