package dev.aldis.topcontrol.usb

import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbInterface
import android.hardware.usb.UsbManager
import android.util.Log
import dev.aldis.topcontrol.ffi.Device
import dev.aldis.topcontrol.ffi.DeviceEvent
import dev.aldis.topcontrol.ffi.DeviceListener
import dev.aldis.topcontrol.ffi.DeviceState
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.VolumeOutcome
import dev.aldis.topcontrol.session.DacLink
import dev.aldis.topcontrol.session.DacTarget
import dev.aldis.topcontrol.session.LinkEvents
import dev.aldis.topcontrol.session.LinkFactory
import java.io.IOException

/**
 * One open session: the USB connection with interface 3 claimed, its
 * reader, the write pipe and the Rust `Device` that drives them.
 */
class UsbDacLink private constructor(
    private val conn: UsbDeviceConnection,
    private val intf: UsbInterface,
    private val device: Device,
) : DacLink {
    companion object {
        private const val TAG = "UsbDacLink"
    }

    /** Opens links on the DAC that [UsbManager] lists under the target's device path. */
    class Factory(private val usb: UsbManager) : LinkFactory {
        override fun open(target: DacTarget, events: LinkEvents): DacLink {
            val dev = usb.deviceList[target.name] ?: throw IOException("the DAC is no longer attached")
            val intf = (0 until dev.interfaceCount).map(dev::getInterface)
                .firstOrNull { it.id == E50.CONTROL_INTERFACE && it.alternateSetting == 0 }
                ?: throw IOException("interface ${E50.CONTROL_INTERFACE} not found")
            val inEp = HidReader.findInEndpoint(intf) ?: throw IOException("IN endpoint not found")
            val conn = usb.openDevice(dev) ?: throw IOException("openDevice failed")
            var claimed = false
            var device: Device? = null
            try {
                // force: detach the kernel's HID driver from interface 3 only.
                claimed = conn.claimInterface(intf, true)
                if (!claimed) throw IOException("claimInterface failed")
                val pipe = DacPipe.open(conn, intf) ?: throw IOException("OUT endpoint not found")
                val created = Device(pipe, Listener(events)).also { device = it }
                val link = UsbDacLink(conn, intf, created)
                link.reader = HidReader.start(conn, inEp, created::pushReport) { end -> link.readerEnded(end, events) }
                return link
            } catch (e: Exception) {
                // Nothing was sent yet: a new Device sends nothing until connect.
                device?.destroy()
                if (claimed) conn.releaseInterface(intf)
                conn.close()
                throw e
            }
        }
    }

    /** Called from a Rust thread; only hands the event on. */
    private class Listener(private val events: LinkEvents) : DeviceListener {
        override fun onEvent(event: DeviceEvent) {
            when (event) {
                is DeviceEvent.Changed -> events.onChanged(event.state)
                is DeviceEvent.Disconnected -> events.onLost(event.reason)
                else -> Unit
            }
        }
    }

    private var reader: HidReader? = null

    @Volatile
    private var closing = false
    private var closed = false

    override fun connect(): DeviceState = device.connect()

    override fun volumeStep(steps: Int, limits: VolumeLimits): VolumeOutcome = device.volumeStep(steps, limits)

    private fun readerEnded(end: ReportPump.End, events: LinkEvents) {
        if (!closing) events.onLost("USB read ended: $end")
    }

    /**
     * Ends the session in this order: stop the Rust session (heartbeat and
     * its reader), stop and join our reader (it cancels its requests), give
     * interface 3 back, close the connection, then free the Rust object.
     */
    override fun close() {
        if (closed) return
        closed = true
        closing = true
        device.shutdown()
        val readerDone = reader?.stop() ?: true
        conn.releaseInterface(intf)
        conn.close()
        if (readerDone) {
            device.destroy()
        } else {
            // Freeing the object while the reader may still call pushReport
            // would throw there; leaving it costs one small allocation.
            Log.w(TAG, "reader thread did not stop; not freeing the Rust Device")
        }
    }
}
