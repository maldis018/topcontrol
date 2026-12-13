package dev.aldis.topcontrol.keys

import org.junit.Assert.assertEquals
import org.junit.Test

class SessionGateTest {
    private val calls = mutableListOf<String>()
    private val gate = SessionGate({ calls += "active $it" }) { calls += "reassert" }

    /** The session starts inactive and becomes active, re-asserted, once media plays to the DAC. */
    @Test
    fun activeOnlyOnceMediaReachesTheDac() {
        gate.onRoute(false)
        assertEquals(emptyList<String>(), calls)
        gate.onRoute(true)
        assertEquals(listOf("active true", "reassert"), calls)
    }

    /** Media moving elsewhere drops the session, so the keys go to the phone; coming back takes them again. */
    @Test
    fun mediaElsewhereDropsTheSession() {
        gate.onRoute(true)
        gate.onRoute(false)
        gate.onRoute(true)
        assertEquals(listOf("active true", "reassert", "active false", "active true", "reassert"), calls)
    }

    /** The same route again changes nothing, so routine audio changes don't re-assert. */
    @Test
    fun sameRouteChangesNothing() {
        gate.onRoute(true)
        gate.onRoute(true)
        assertEquals(listOf("active true", "reassert"), calls)
    }
}
