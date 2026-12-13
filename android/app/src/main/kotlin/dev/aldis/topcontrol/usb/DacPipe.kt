package dev.aldis.topcontrol.usb

import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbInterface
import dev.aldis.topcontrol.ffi.ReportSink

/**
 * The write pipe: the only file the safety grep lets name the OUT endpoint
 * (0x02 on interface 3). It builds no frames. Rust's `Device` hands it
 * exactly the 16 bytes of a frame that already passed `GuardedBytes` and
 * `check_outgoing`, and it sends them as one interrupt OUT transfer. No
 * framing, no retries, nothing else.
 */
class DacPipe internal constructor(private val transfer: (ByteArray) -> Int) : ReportSink {
    companion object {
        const val OUT_ENDPOINT_ADDRESS = 0x02
        const val FRAME_LEN = 16
        private const val TIMEOUT_MS = 100

        /** The pipe for interface 3's interrupt OUT endpoint, or null if the interface has none. */
        fun open(conn: UsbDeviceConnection, intf: UsbInterface): DacPipe? {
            if (intf.id != E50.CONTROL_INTERFACE) return null
            for (i in 0 until intf.endpointCount) {
                val ep = intf.getEndpoint(i)
                if (ep.address == OUT_ENDPOINT_ADDRESS &&
                    ep.direction == UsbConstants.USB_DIR_OUT &&
                    ep.type == UsbConstants.USB_ENDPOINT_XFER_INT
                ) {
                    return DacPipe { frame -> conn.bulkTransfer(ep, frame, FRAME_LEN, TIMEOUT_MS) }
                }
            }
            return null
        }
    }

    /** Sends one frame. False if it isn't 16 bytes (nothing is sent) or the transfer didn't write all 16. */
    override fun send(frame: ByteArray): Boolean {
        if (frame.size != FRAME_LEN) return false
        return transfer(frame) == FRAME_LEN
    }
}
