package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.session.FakeScheduler
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class KeysRouteTest {
    private val scheduler = FakeScheduler()
    private var now = RouteSample.ON_DAC
    private val changes = mutableListOf<Boolean>()
    private val route = KeysRoute(scheduler, { now }) { changes += it }

    private fun look(sample: RouteSample): Boolean {
        now = sample
        return route.recheck()
    }

    /** Media's route being the DAC gives the keys at once; the DAC going away takes them at once. */
    @Test
    fun dacGivesAndTakesAtOnce() {
        assertTrue(look(RouteSample.ON_DAC))
        assertFalse(look(RouteSample.NO_DAC))
        assertEquals(listOf(true, false), changes)
    }

    /** A flap shorter than RELEASE_AFTER_MS (a track change, a route blip) leaves the keys with the DAC. */
    @Test
    fun shortFlapKeepsTheKeys() {
        look(RouteSample.ON_DAC)
        look(RouteSample.ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS - 1)
        look(RouteSample.ON_DAC)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS)
        assertEquals(listOf(true), changes)
    }

    /** Media back on the DAC ends the wait, so going elsewhere again starts a fresh one. */
    @Test
    fun backOnTheDacStartsTheWaitAgain() {
        look(RouteSample.ON_DAC)
        look(RouteSample.ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS - 1)
        look(RouteSample.ON_DAC)
        look(RouteSample.ELSEWHERE)
        scheduler.advance(1)
        assertTrue(route.onDac)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS)
        assertFalse(route.onDac)
    }

    /**
     * Media's route staying on another device for RELEASE_AFTER_MS gives
     * the keys to the phone, playing or not: music paused with earbuds
     * connected leaves the keys on the earbuds, not on a silent DAC.
     */
    @Test
    fun routeElsewhereReleases() {
        look(RouteSample.ON_DAC)
        look(RouteSample.ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS - 1)
        assertTrue(route.onDac)
        scheduler.advance(1)
        assertFalse(route.onDac)
        assertEquals(listOf(true, false), changes)
    }

    /** A release only lands if media's route is still not the DAC when it's due. */
    @Test
    fun releaseChecksAgainWhenDue() {
        look(RouteSample.ON_DAC)
        look(RouteSample.ELSEWHERE)
        now = RouteSample.ON_DAC
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS)
        assertTrue(route.onDac)
    }

    /** Media routed elsewhere never gives the keys to the DAC, however long it stays there. */
    @Test
    fun elsewhereNeverGivesTheKeys() {
        assertFalse(look(RouteSample.ELSEWHERE))
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS * 5)
        assertFalse(look(RouteSample.ELSEWHERE))
        assertTrue(changes.isEmpty())
    }

    /** Repeated looks while media stays elsewhere don't push the release back. */
    @Test
    fun repeatedLooksDoNotPostponeTheRelease() {
        look(RouteSample.ON_DAC)
        look(RouteSample.ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS - 1)
        look(RouteSample.ELSEWHERE)
        scheduler.advance(1)
        assertFalse(route.onDac)
    }
}
