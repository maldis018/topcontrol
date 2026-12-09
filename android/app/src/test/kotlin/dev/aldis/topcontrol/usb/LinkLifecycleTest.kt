package dev.aldis.topcontrol.usb

import dev.aldis.topcontrol.ffi.DeviceState
import dev.aldis.topcontrol.session.LinkEvents
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

class LinkLifecycleTest {
    private val calls = mutableListOf<String>()
    private val lost = mutableListOf<String>()
    private var readerStops = true

    private val parts = object : LinkParts {
        override fun stopSession() {
            calls += "stopSession"
        }

        override fun stopReader(): Boolean {
            calls += "stopReader"
            return readerStops
        }

        override fun releaseUsb() {
            calls += "releaseUsb"
        }

        override fun freeSession() {
            calls += "freeSession"
        }
    }

    private val events = object : LinkEvents {
        override fun onChanged(state: DeviceState) = Unit

        override fun onLost(reason: String) {
            lost += reason
        }
    }

    private val lifecycle = LinkLifecycle(parts, events)

    /** Teardown runs in order: Rust session, our reader, USB, and the Rust object last. */
    @Test
    fun closeTearsDownInOrder() {
        lifecycle.close()
        assertEquals(listOf("stopSession", "stopReader", "releaseUsb", "freeSession"), calls)
    }

    /** A reader that didn't stop keeps the Rust object alive, since it may still push to it. */
    @Test
    fun objectIsKeptWhenTheReaderDidNotStop() {
        readerStops = false
        assertFalse(lifecycle.close())
        assertEquals(listOf("stopSession", "stopReader", "releaseUsb"), calls)
    }

    /** A repeat close after a reader that didn't stop still reports that, and frees nothing. */
    @Test
    fun repeatCloseKeepsTheFirstResult() {
        readerStops = false
        lifecycle.close()
        assertFalse(lifecycle.close())
        assertEquals(3, calls.size)
    }

    /** A second close does nothing. */
    @Test
    fun closeIsIdempotent() {
        lifecycle.close()
        lifecycle.close()
        assertEquals(4, calls.size)
    }

    /** The reader ending on its own is a lost link. */
    @Test
    fun readerEndingOnItsOwnIsALostLink() {
        lifecycle.readerEnded(ReportPump.End.FAILED)
        assertEquals(listOf("USB read ended: FAILED"), lost)
    }

    /** The reader ending because we closed the link is not reported as lost. */
    @Test
    fun readerEndingAfterCloseIsNotReported() {
        lifecycle.close()
        lifecycle.readerEnded(ReportPump.End.STOPPED)
        assertEquals(emptyList<String>(), lost)
    }
}
