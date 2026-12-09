package dev.aldis.topcontrol.usb

import dev.aldis.topcontrol.session.LinkEvents

/** The parts of an open link that [LinkLifecycle] tears down. */
interface LinkParts {
    /** Stops the Rust session: its heartbeat and its side of the reader. */
    fun stopSession()

    /** Stops our reader and waits for it. True once its thread has ended. */
    fun stopReader(): Boolean

    /** Gives interface 3 back and closes the USB connection. */
    fun releaseUsb()

    /** Frees the Rust object. */
    fun freeSession()
}

/**
 * When a link reports itself lost, and the order it is torn down in. Apart
 * from Android's USB classes, so it runs in JVM tests.
 */
class LinkLifecycle(private val parts: LinkParts, private val events: LinkEvents) {
    // Written on the session thread, read on the reader thread.
    @Volatile
    private var closing = false
    private var closeResult = true

    /** The reader stopped. Only a stop we didn't ask for is a lost link. */
    fun readerEnded(end: ReportPump.End) {
        if (!closing) events.onLost("USB read ended: $end")
    }

    /**
     * Stops the Rust session, then our reader (it cancels its requests),
     * then gives the interface back and closes the connection, and only then
     * frees the Rust object. Returns false when the reader didn't stop: the
     * object is then kept, since the reader may still call pushReport on it.
     * Idempotent: later calls do nothing and return the first call's result.
     */
    fun close(): Boolean {
        if (closing) return closeResult
        closing = true
        parts.stopSession()
        val readerDone = parts.stopReader()
        parts.releaseUsb()
        if (readerDone) parts.freeSession()
        closeResult = readerDone
        return readerDone
    }
}
