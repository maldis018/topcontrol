package dev.aldis.topcontrol.usb

import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbInterface
import android.hardware.usb.UsbManager
import android.util.Log
import dev.aldis.topcontrol.ffi.Device
import dev.aldis.topcontrol.ffi.DeviceEvent
import dev.aldis.topcontrol.ffi.DeviceListener
import dev.aldis.topcontrol.ffi.DeviceState
import dev.aldis.topcontrol.ffi.Input
import dev.aldis.topcontrol.ffi.Output
import dev.aldis.topcontrol.ffi.PeqPreset
import dev.aldis.topcontrol.ffi.SettingOutcome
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
    events: LinkEvents,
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
            // Nothing was sent if this fails: a new Device sends nothing until connect.
            return withUndo { undo ->
                undo.push(conn::close)
                // force: detach the kernel's HID driver from interface 3 only.
                if (!conn.claimInterface(intf, true)) throw IOException("claimInterface failed")
                undo.push { conn.releaseInterface(intf) }
                val pipe = DacPipe.open(conn, intf) ?: throw IOException("OUT endpoint not found")
                val created = Device(pipe, Listener(events))
                undo.push(created::destroy)
                val link = UsbDacLink(conn, intf, created, events)
                link.reader = HidReader.start(conn, inEp, created::pushReport, link.lifecycle::readerEnded)
                link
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

    private val lifecycle = LinkLifecycle(
        object : LinkParts {
            override fun stopSession() = device.shutdown()

            override fun stopReader(): Boolean = reader?.stop() ?: true

            override fun releaseUsb() {
                conn.releaseInterface(intf)
                conn.close()
            }

            override fun freeSession() = device.destroy()
        },
        events,
    )

    override fun connect(): DeviceState = device.connect()

    override fun volumeStep(steps: Int, limits: VolumeLimits): VolumeOutcome = device.volumeStep(steps, limits)

    override fun setVolumeDb(db: Double, limits: VolumeLimits): VolumeOutcome = device.setVolumeDb(db, limits)

    override fun setMuted(muted: Boolean): SettingOutcome = device.setMuted(muted)

    override fun setPower(on: Boolean): SettingOutcome = device.setPower(on)

    override fun setInput(input: Input): SettingOutcome = device.setInput(input)

    override fun setOutput(output: Output): SettingOutcome = device.setOutput(output)

    override fun setPeqPreset(preset: PeqPreset): SettingOutcome = device.setPeqPreset(preset)

    override fun lowerVolumeBy(db: Double): VolumeOutcome = device.lowerVolumeBy(db)

    override fun close() {
        if (!lifecycle.close()) {
            // Leaving the Rust object costs one small allocation; freeing it
            // while the reader may still call pushReport would throw there.
            Log.w(TAG, "reader thread did not stop; not freeing the Rust Device")
        }
    }
}
