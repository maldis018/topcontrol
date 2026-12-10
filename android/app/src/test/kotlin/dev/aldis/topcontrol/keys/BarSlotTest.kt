package dev.aldis.topcontrol.keys

import org.junit.Assert.assertEquals
import org.junit.Test

class BarSlotTest {
    private val slot = BarSlot()
    private val bar = FakeBar()

    /** A bar that connects after the scale was set gets the scale and the latest position at once. */
    @Test
    fun connectingBarGetsTheCurrentState() {
        slot.install(80, 10)
        slot.show(40)
        slot.connect(bar)
        assertEquals(listOf("install 80 40"), bar.calls)
    }

    /** While connected, changes go straight through; after it disconnects they stop. */
    @Test
    fun forwardsOnlyWhileConnected() {
        slot.install(80, 10)
        slot.connect(bar)
        slot.show(12)
        slot.disconnect(bar)
        slot.show(14)
        assertEquals(listOf("install 80 10", "show 12"), bar.calls)
    }

    /** An older service's bar going away leaves the newer one connected. */
    @Test
    fun oldBarDisconnectingKeepsTheNewOne() {
        val old = FakeBar()
        slot.install(80, 10)
        slot.connect(old)
        slot.connect(bar)
        slot.disconnect(old)
        slot.show(12)
        assertEquals(listOf("install 80 10", "show 12"), bar.calls)
    }

    /** A bar that connects before any scale gets nothing until there is one. */
    @Test
    fun noScaleNoInstall() {
        slot.connect(bar)
        slot.install(80, 0)
        assertEquals(listOf("install 80 0"), bar.calls)
    }
}
