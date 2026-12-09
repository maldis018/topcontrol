package dev.aldis.topcontrol.usb

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class DacPipeTest {
    /** The 16 frame bytes go out as they are, in one transfer. */
    @Test
    fun sendsTheFrameUnchanged() {
        val sent = mutableListOf<ByteArray>()
        val frame = ByteArray(16) { it.toByte() }
        assertTrue(DacPipe { sent += it; 16 }.send(frame))
        assertEquals(1, sent.size)
        assertSame(frame, sent[0])
    }

    /** Anything but 16 bytes is refused and nothing is sent. */
    @Test
    fun refusesOtherSizes() {
        var transfers = 0
        val pipe = DacPipe { transfers++; it.size }
        assertFalse(pipe.send(ByteArray(17)))
        assertFalse(pipe.send(ByteArray(15)))
        assertEquals(0, transfers)
    }

    /** A failed or short transfer is reported to Rust as a failure, with no retry. */
    @Test
    fun failedOrShortTransferIsAFailure() {
        var transfers = 0
        assertFalse(DacPipe { transfers++; -1 }.send(ByteArray(16)))
        assertFalse(DacPipe { transfers++; 8 }.send(ByteArray(16)))
        assertEquals(2, transfers)
    }
}
