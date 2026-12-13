package dev.aldis.topcontrol.usb

import dev.aldis.topcontrol.usb.ReportPump.End
import dev.aldis.topcontrol.usb.ReportPump.Wait
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test

class ReportPumpTest {
    /** Plays back [waits] in order, then reports that the test stopped the loop. */
    private class Script(vararg waits: Wait) : ReportPump.InQueue {
        private val left = ArrayDeque(waits.toList())
        val done get() = left.isEmpty()

        override fun await(timeoutMs: Long): Wait = left.removeFirstOrNull() ?: Wait.TimedOut
    }

    private fun report(vararg b: Int) = Wait.Done(ByteArray(16).also { b.forEachIndexed { i, v -> it[i] = v.toByte() } }, requeued = true)

    private fun idle() = Wait.Done(ByteArray(16), requeued = true)

    private fun run(queue: Script, forward: (ByteArray) -> Boolean = { true }): Pair<ReportPump, End> {
        val pump = ReportPump(queue, forward)
        return pump to pump.run { queue.done }
    }

    /** All-zero reports are counted, not forwarded; the others go to Rust unchanged. */
    @Test
    fun idleReportsAreDroppedAndOthersForwarded() {
        val got = mutableListOf<ByteArray>()
        val (pump, end) = run(Script(idle(), report(0xa5, 0x71), idle(), idle())) { got += it; true }
        assertEquals(End.STOPPED, end)
        assertEquals(3, pump.idle)
        assertEquals(1, got.size)
        assertArrayEquals(report(0xa5, 0x71).bytes, got[0])
    }

    /** A report that's zero in its first bytes but not later is still a report, not idle. */
    @Test
    fun nonZeroTailIsForwarded() {
        val bytes = ByteArray(16).also { it[15] = 1 }
        val (pump, _) = run(Script(Wait.Done(bytes, requeued = true)))
        assertEquals(1, pump.forwarded)
    }

    /** Once Rust says the session is gone, the loop stops instead of reading on. */
    @Test
    fun stopsWhenRustRefusesAReport() {
        val queue = Script(report(1), report(2))
        val (pump, end) = run(queue) { false }
        assertEquals(End.SESSION_GONE, end)
        assertEquals(1, pump.forwarded)
    }

    /** A run of failed waits (a detach the broadcast missed) ends the loop. */
    @Test
    fun repeatedFailuresEndTheLoop() {
        val waits = Array<Wait>(ReportPump.MAX_FAILURES_IN_A_ROW) { Wait.Failed }
        val (_, end) = run(Script(*waits, report(1)))
        assertEquals(End.FAILED, end)
    }

    /** Failures that a good report interrupts don't add up to an end. */
    @Test
    fun aGoodReportResetsTheFailureCount() {
        val few = Array<Wait>(ReportPump.MAX_FAILURES_IN_A_ROW - 1) { Wait.Failed }
        val (pump, end) = run(Script(*few, idle(), *few))
        assertEquals(End.STOPPED, end)
        assertEquals(2L * few.size, pump.errors)
    }

    /** A request that couldn't go back on the queue ends the loop (it would shrink to nothing). */
    @Test
    fun failedRequeueEndsTheLoop() {
        val (_, end) = run(Script(Wait.Done(ByteArray(16), requeued = false), report(1)))
        assertEquals(End.FAILED, end)
    }
}
