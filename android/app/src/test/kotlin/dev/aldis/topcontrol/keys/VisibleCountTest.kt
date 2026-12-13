package dev.aldis.topcontrol.keys

import org.junit.Assert.assertEquals
import org.junit.Test

class VisibleCountTest {
    private val calls = mutableListOf<Boolean>()
    private val count = VisibleCount { calls += it }

    /** The first start makes the app visible and the last stop hides it. */
    @Test
    fun firstStartAndLastStop() {
        count.onStarted()
        count.onStopped()
        assertEquals(listOf(true, false), calls)
    }

    /**
     * A new instance started before the old one's stop arrives: the app
     * stays visible, so the session isn't told it's hidden (and doesn't
     * close as idle) while it's on screen.
     */
    @Test
    fun overlappingInstancesStayVisible() {
        count.onStarted()
        count.onStarted()
        count.onStopped()
        assertEquals(listOf(true), calls)
        count.onStopped()
        assertEquals(listOf(true, false), calls)
    }

    /** A stray stop with nothing started counted doesn't hide the app twice or swallow the next start. */
    @Test
    fun strayStopIsIgnored() {
        count.onStopped()
        count.onStarted()
        assertEquals(listOf(true), calls)
    }
}
