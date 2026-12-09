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
    var onDac = true
    var fixed = false
    var level = 8
    val max = 16
    var heldAt: Int? = null
    var db: (Int) -> Double = { i -> (i - max) * 2.0 }
    var raises = 0
    var pendingRaise = false
    val sets = mutableListOf<Int>()

    override fun routeIsDac() = onDac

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

/** Keeps each lowering until the test answers it, and records restores. */
class FakeDac : DacVolume {
    val lowerings = mutableListOf<Double>()
    val restores = mutableListOf<Double>()
    var floor = -60.0
    private val pending = mutableListOf<(SessionOwner.Lowered?) -> Unit>()

    override fun lowerBy(db: Double, done: (SessionOwner.Lowered?) -> Unit) {
        lowerings += db
        pending += done
    }

    override fun setTo(db: Double) {
        restores += db
    }

    override fun floorDb() = floor

    /** Answers the oldest lowering: the DAC went from [beforeDb] to [afterDb]. */
    fun answer(beforeDb: Double, afterDb: Double, sent: Boolean = true) =
        pending.removeAt(0)(SessionOwner.Lowered(beforeDb, VolumeOutcome(afterDb, sent, null)))

    fun fail() = pending.removeAt(0)(null)
}

class MediaVolumeHoldTest {
    private val media = FakeMediaVolume()
    private val dac = FakeDac()
    private val scheduler = FakeScheduler()
    private val statuses = mutableListOf<HoldStatus>()
    private val hold = MediaVolumeHold(media, dac, scheduler) { statuses += it }

    /** The E50 II route appears (the hold starts off it). */
    private fun routeAppears() {
        media.onDac = true
        hold.onAudioChanged()
    }

    private fun routeGoes() {
        media.onDac = false
        hold.onAudioChanged()
    }

    private fun answer(beforeDb: Double, afterDb: Double, sent: Boolean = true) {
        dac.answer(beforeDb, afterDb, sent)
        scheduler.drain()
    }

    /** Media volume is raised only after the DAC was lowered by the same number of dB, confirmed. */
    @Test
    fun raisesOnlyAfterAConfirmedLower() {
        routeAppears()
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
        routeAppears()
        dac.fail()
        scheduler.drain()
        assertEquals(0, media.raises)
        assertEquals(HoldStatus.NOT_LOWERED, hold.status)
    }

    /** A lowering that covered less than the raise (the DAC hit its bottom, say) leaves media volume alone. */
    @Test
    fun lowerThatDoesNotCoverTheRaiseDoesNotRaise() {
        routeAppears()
        answer(beforeDb = -30.0, afterDb = -45.5)
        assertEquals(0, media.raises)
        assertEquals(HoldStatus.NOT_LOWERED, hold.status)
    }

    /** A lowering that sent nothing leaves media volume alone, whatever volume it reports. */
    @Test
    fun lowerThatSentNothingDoesNotRaise() {
        routeAppears()
        answer(beforeDb = -30.0, afterDb = -60.0, sent = false)
        assertEquals(0, media.raises)
    }

    /** A failed lowering isn't retried in the same route session, only after a re-plug. */
    @Test
    fun failedLowerWaitsForANewRouteSession() {
        routeAppears()
        dac.fail()
        scheduler.drain()
        hold.onAudioChanged()
        hold.onAudioChanged()
        assertEquals(1, dac.lowerings.size)
        routeGoes()
        routeAppears()
        assertEquals(2, dac.lowerings.size)
    }

    /** More changes in the same route session, after a raise, send no further lowering. */
    @Test
    fun oneTryPerRouteSession() {
        routeAppears()
        answer(beforeDb = -30.0, afterDb = -46.0)
        media.level = 12
        hold.onAudioChanged()
        hold.onAudioChanged()
        assertEquals(1, dac.lowerings.size)
    }

    /** Off the E50 II route (speaker, headphones, no permission, or can't tell) nothing is lowered or raised. */
    @Test
    fun offTheDacRouteNothingHappens() {
        media.onDac = false
        hold.onAudioChanged()
        hold.onAudioChanged()
        assertTrue(dac.lowerings.isEmpty())
        assertEquals(0, media.raises)
        assertEquals(HoldStatus.OFF_ROUTE, hold.status)
    }

    /** If the route leaves the E50 II while the DAC is being lowered, media volume isn't raised. */
    @Test
    fun routeChangeDuringTheLowerDoesNotRaise() {
        routeAppears()
        media.onDac = false
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(0, media.raises)
    }

    /** If media volume dropped while the DAC was being lowered, the lowering no longer covers the raise. */
    @Test
    fun mediaDropDuringTheLowerDoesNotRaise() {
        routeAppears()
        media.level = 4
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(0, media.raises)
        assertEquals(HoldStatus.BELOW_MAX, hold.status)
    }

    /** A raise Android holds (safe volume) is replaced at once by the index it allowed, so nothing stays pending. */
    @Test
    fun heldRaiseIsNotLeftPending() {
        media.heldAt = 8
        routeAppears()
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(HoldStatus.SYSTEM_HELD, hold.status)
        assertEquals(listOf(8), media.sets)
        assertFalse(media.pendingRaise)
    }

    /** A refused raise turns the DAC back up by the whole lowering, to where it was. */
    @Test
    fun refusedRaiseRestoresTheDac() {
        media.heldAt = 8
        routeAppears()
        answer(beforeDb = -30.0, afterDb = -46.0)
        assertEquals(listOf(-30.0), dac.restores)
    }

    /** A partly held raise turns the DAC back up only by what media volume didn't rise. */
    @Test
    fun partialRaiseRestoresTheUncoveredPart() {
        media.heldAt = 12
        routeAppears()
        answer(beforeDb = -30.0, afterDb = -46.0)
        // Media rose 8 dB of the 16, so the DAC goes back up 8 dB: 8 dB under where it was.
        assertEquals(listOf(-38.0), dac.restores)
        assertEquals(HoldStatus.SYSTEM_HELD, hold.status)
    }

    /** A restore that would land under the floor is skipped, since setVolumeDb would go to the floor (louder) instead. */
    @Test
    fun restoreUnderTheFloorIsSkipped() {
        media.heldAt = 8
        routeAppears()
        answer(beforeDb = -70.0, afterDb = -86.0)
        assertTrue(dac.restores.isEmpty())
    }

    /** Android holding the raise is accepted: no further tries on this route. */
    @Test
    fun systemHoldIsNotRetried() {
        media.heldAt = 10
        routeAppears()
        answer(beforeDb = -30.0, afterDb = -46.0)
        hold.onAudioChanged()
        assertEquals(HoldStatus.SYSTEM_HELD, hold.status)
        assertEquals(1, dac.lowerings.size)
        assertEquals(1, media.raises)
    }

    /** A new E50 II route session (the route left and came back) gets its own try. */
    @Test
    fun newRouteSessionTriesAgain() {
        media.heldAt = 10
        routeAppears()
        answer(beforeDb = -30.0, afterDb = -46.0)
        routeGoes()
        routeAppears()
        assertEquals(2, dac.lowerings.size)
    }

    /** A drop below the maximum later in the route session isn't fought; it's only shown. */
    @Test
    fun laterDropIsNotFought() {
        media.level = 16
        routeAppears()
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
            routeGoes()
            routeAppears()
            assertEquals(HoldStatus.UNMEASURED, hold.status)
        }
        assertTrue(dac.lowerings.isEmpty())
        assertEquals(0, media.raises)
    }

    /** A fixed volume is reported and left alone. */
    @Test
    fun fixedVolumeIsLeftAlone() {
        media.fixed = true
        routeAppears()
        assertTrue(dac.lowerings.isEmpty())
        assertEquals(HoldStatus.FIXED, hold.status)
    }

    /** Changes while a lowering is running don't start a second one. */
    @Test
    fun oneLowerAtATime() {
        routeAppears()
        routeGoes()
        routeAppears()
        assertEquals(1, dac.lowerings.size)
    }

    /** Each status is reported once, as it changes. */
    @Test
    fun statusChangesAreReported() {
        routeAppears()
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
        assertEquals(setOf(HoldStatus.SYSTEM_HELD, HoldStatus.NOT_LOWERED, HoldStatus.UNMEASURED), told)
    }

    /** Every state the hold can stop in below the maximum has a message for the help text. */
    @Test
    fun everyStateBelowTheMaximumIsExplained() {
        for (s in listOf(HoldStatus.SYSTEM_HELD, HoldStatus.NOT_LOWERED, HoldStatus.UNMEASURED, HoldStatus.BELOW_MAX)) {
            assertTrue(s.name, holdMessage(s) != null)
        }
    }
}
