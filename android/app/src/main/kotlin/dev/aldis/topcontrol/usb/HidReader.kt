package dev.aldis.topcontrol.usb

import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbEndpoint
import android.hardware.usb.UsbInterface
import android.hardware.usb.UsbRequest
import android.util.Log
import java.nio.ByteBuffer
import java.util.concurrent.TimeoutException

/**
 * The read side of interface 3: interrupt IN endpoint 0x83, with
 * [QUEUE_DEPTH] queued requests (spike 2: lossless at the full 2000 reports
 * a second, at the lowest CPU cost). Reads only. One of the two files the
 * safety grep lets use USB transfers; the other is DacPipe.kt.
 */
class HidReader private constructor(
    private val queue: UsbRequestQueue,
    forward: (ByteArray) -> Boolean,
    private val onEnd: (ReportPump.End) -> Unit,
) {
    companion object {
        const val IN_ENDPOINT_ADDRESS = 0x83
        const val QUEUE_DEPTH = 4
        private const val TAG = "HidReader"
        private const val JOIN_MS = 2_000L

        /** The IN endpoint on interface 3, or null. */
        fun findInEndpoint(intf: UsbInterface): UsbEndpoint? {
            if (intf.id != E50.CONTROL_INTERFACE) return null
            for (i in 0 until intf.endpointCount) {
                val ep = intf.getEndpoint(i)
                if (ep.address == IN_ENDPOINT_ADDRESS && ep.direction == UsbConstants.USB_DIR_IN) return ep
            }
            return null
        }

        /**
         * Queues the requests and starts the reader thread. [forward] gets each
         * non-idle report; [onEnd] runs on the reader thread when it stops.
         */
        fun start(
            conn: UsbDeviceConnection,
            ep: UsbEndpoint,
            forward: (ByteArray) -> Boolean,
            onEnd: (ReportPump.End) -> Unit,
        ): HidReader {
            val reader = HidReader(UsbRequestQueue.open(conn, ep, QUEUE_DEPTH), forward, onEnd)
            reader.thread.start()
            return reader
        }
    }

    @Volatile
    private var stopRequested = false
    private val pump = ReportPump(queue, forward)
    private val thread = Thread(::run, "topcontrol-hid-reader")

    private fun run() {
        val end = try {
            pump.run { stopRequested }
        } catch (e: Exception) {
            Log.e(TAG, "reader failed", e)
            ReportPump.End.FAILED
        } finally {
            queue.close()
        }
        Log.i(TAG, "reader ended: $end, idle ${pump.idle}, forwarded ${pump.forwarded}, errors ${pump.errors}")
        onEnd(end)
    }

    /** Stops the reader and waits for it. Returns false if the thread is still running. */
    fun stop(): Boolean {
        stopRequested = true
        if (Thread.currentThread() !== thread) thread.join(JOIN_MS)
        return !thread.isAlive
    }
}

/**
 * The read loop, apart from Android's USB classes so it runs in JVM tests.
 * Drops all-zero idle reports (it only counts them), hands every other
 * report to [forward] unchanged, and never interprets one.
 */
class ReportPump(private val queue: InQueue, private val forward: (ByteArray) -> Boolean) {
    companion object {
        const val WAIT_MS = 100L

        /** Failed waits in a row that end the loop, as after a detach the broadcast missed. */
        const val MAX_FAILURES_IN_A_ROW = 10
    }

    /** Why [run] returned. */
    enum class End {
        /** [run]'s stop condition became true. */
        STOPPED,

        /** [forward] returned false: the Rust session is gone. */
        SESSION_GONE,

        /** The USB side failed: repeated failed waits, or a request that couldn't be queued again. */
        FAILED,
    }

    /** One completed wait on the queue. */
    sealed interface Wait {
        /** A transfer finished with [bytes]; [requeued] says whether its request went back on the queue. */
        class Done(val bytes: ByteArray, val requeued: Boolean) : Wait

        data object TimedOut : Wait

        data object Failed : Wait
    }

    interface InQueue {
        fun await(timeoutMs: Long): Wait
    }

    var idle = 0L
        private set
    var forwarded = 0L
        private set
    var errors = 0L
        private set

    fun run(stop: () -> Boolean): End {
        var failuresInARow = 0
        while (!stop()) {
            when (val w = queue.await(WAIT_MS)) {
                Wait.TimedOut -> continue
                Wait.Failed -> {
                    errors++
                    if (++failuresInARow >= MAX_FAILURES_IN_A_ROW) return End.FAILED
                }
                is Wait.Done -> {
                    failuresInARow = 0
                    val bytes = w.bytes
                    if (bytes.isNotEmpty()) {
                        if (bytes.all { it.toInt() == 0 }) {
                            idle++
                        } else {
                            forwarded++
                            if (!forward(bytes)) return End.SESSION_GONE
                        }
                    }
                    if (!w.requeued) return End.FAILED
                }
            }
        }
        return End.STOPPED
    }
}

/** [QUEUE_DEPTH][HidReader.QUEUE_DEPTH] requests kept queued on the IN endpoint. */
private class UsbRequestQueue private constructor(
    private val conn: UsbDeviceConnection,
    private val requests: List<UsbRequest>,
) : ReportPump.InQueue {
    companion object {
        private const val READ_LEN = 64
        private const val DRAIN_MS = 200L

        fun open(conn: UsbDeviceConnection, ep: UsbEndpoint, depth: Int): UsbRequestQueue {
            val requests = ArrayList<UsbRequest>(depth)
            try {
                repeat(depth) {
                    val r = UsbRequest()
                    requests += r
                    check(r.initialize(conn, ep)) { "UsbRequest.initialize failed" }
                    val buf = ByteBuffer.allocateDirect(READ_LEN)
                    r.clientData = buf
                    check(r.queue(buf)) { "UsbRequest.queue failed" }
                }
            } catch (e: Exception) {
                UsbRequestQueue(conn, requests).close()
                throw e
            }
            return UsbRequestQueue(conn, requests)
        }
    }

    override fun await(timeoutMs: Long): ReportPump.Wait {
        val r = try {
            conn.requestWait(timeoutMs)
        } catch (e: TimeoutException) {
            return ReportPump.Wait.TimedOut
        } ?: return ReportPump.Wait.Failed
        val buf = r.clientData as ByteBuffer
        val bytes = ByteArray(buf.position())
        buf.flip()
        buf.get(bytes)
        buf.clear()
        return ReportPump.Wait.Done(bytes, r.queue(buf))
    }

    /** Cancels the requests, collects what they return, and frees them. */
    fun close() {
        requests.forEach { it.cancel() }
        for (i in requests.indices) {
            val returned = try {
                conn.requestWait(DRAIN_MS)
            } catch (e: TimeoutException) {
                null
            }
            if (returned == null) break
        }
        requests.forEach { it.close() }
    }
}
