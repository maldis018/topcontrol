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

    /** A track skip in the music app (playback stops for a moment, no route seen) leaves the keys with the DAC. */
    @Test
    fun trackSkipBlipKeepsTheKeys() {
        look(RouteSample.ON_DAC)
        look(RouteSample.IDLE_ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS * 5)
        assertTrue(look(RouteSample.ON_DAC))
        assertEquals(listOf(true), changes)
    }

    /** Media seen playing elsewhere for less than RELEASE_AFTER_MS, in the background, doesn't take the keys. */
    @Test
    fun shortPlayElsewhereKeepsTheKeys() {
        route.onVisible(false)
        look(RouteSample.ON_DAC)
        look(RouteSample.PLAYING_ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS - 1)
        look(RouteSample.ON_DAC)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS)
        assertEquals(listOf(true), changes)
    }

    /** Media back on the DAC ends the wait, so playing elsewhere again starts a fresh one. */
    @Test
    fun backOnTheDacStartsTheWaitAgain() {
        route.onVisible(false)
        look(RouteSample.ON_DAC)
        look(RouteSample.PLAYING_ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS - 1)
        look(RouteSample.ON_DAC)
        look(RouteSample.PLAYING_ELSEWHERE)
        scheduler.advance(1)
        assertTrue(route.onDac)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS)
        assertFalse(route.onDac)
    }

    /** A pause right after media was seen elsewhere cancels the release: nothing playing never takes the keys. */
    @Test
    fun pauseCancelsTheRelease() {
        route.onVisible(false)
        look(RouteSample.ON_DAC)
        look(RouteSample.PLAYING_ELSEWHERE)
        look(RouteSample.IDLE_ELSEWHERE)
        now = RouteSample.PLAYING_ELSEWHERE
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS)
        assertTrue(route.onDac)
    }

    /** Media playing to another device, in the background, for RELEASE_AFTER_MS gives the keys to the phone. */
    @Test
    fun playingElsewhereInTheBackgroundReleases() {
        route.onVisible(false)
        look(RouteSample.ON_DAC)
        look(RouteSample.PLAYING_ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS - 1)
        assertTrue(route.onDac)
        scheduler.advance(1)
        assertFalse(route.onDac)
        assertEquals(listOf(true, false), changes)
    }

    /** A release only lands if media is still playing elsewhere when it's due. */
    @Test
    fun releaseChecksAgainWhenDue() {
        route.onVisible(false)
        look(RouteSample.ON_DAC)
        look(RouteSample.PLAYING_ELSEWHERE)
        now = RouteSample.IDLE_ELSEWHERE
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS)
        assertTrue(route.onDac)
    }

    /** While the app is visible, media playing elsewhere doesn't take the keys. */
    @Test
    fun visibleKeepsTheKeys() {
        route.onVisible(true)
        look(RouteSample.ON_DAC)
        look(RouteSample.PLAYING_ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS * 2)
        assertTrue(look(RouteSample.PLAYING_ELSEWHERE))
    }

    /** Coming to the front cancels a release that was waiting; going to the back starts one. */
    @Test
    fun visibilityCancelsAndStartsTheRelease() {
        route.onVisible(false)
        look(RouteSample.ON_DAC)
        look(RouteSample.PLAYING_ELSEWHERE)
        route.onVisible(true)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS)
        assertTrue(route.onDac)
        route.onVisible(false)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS)
        assertFalse(route.onDac)
    }

    /** Becoming visible during a release that's due doesn't let it land. */
    @Test
    fun releaseDueWhileVisibleDoesNotLand() {
        route.onVisible(false)
        look(RouteSample.ON_DAC)
        look(RouteSample.PLAYING_ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS - 1)
        route.onVisible(true)
        scheduler.advance(1)
        assertTrue(route.onDac)
    }

    /** A pause in between starts the wait again: an earlier wait doesn't land early. */
    @Test
    fun aPauseRestartsTheWait() {
        route.onVisible(false)
        look(RouteSample.ON_DAC)
        look(RouteSample.PLAYING_ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS - 1)
        look(RouteSample.PLAYING_ELSEWHERE)
        look(RouteSample.IDLE_ELSEWHERE)
        look(RouteSample.PLAYING_ELSEWHERE)
        scheduler.advance(1)
        assertTrue(route.onDac)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS)
        assertFalse(route.onDac)
    }

    /** Repeated looks while media plays elsewhere don't push the release back. */
    @Test
    fun repeatedLooksDoNotPostponeTheRelease() {
        route.onVisible(false)
        look(RouteSample.ON_DAC)
        look(RouteSample.PLAYING_ELSEWHERE)
        scheduler.advance(KeysRoute.RELEASE_AFTER_MS - 1)
        look(RouteSample.PLAYING_ELSEWHERE)
        scheduler.advance(1)
        assertFalse(route.onDac)
    }
}
