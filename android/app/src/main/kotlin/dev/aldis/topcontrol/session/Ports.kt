package dev.aldis.topcontrol.session

import dev.aldis.topcontrol.ffi.DeviceState
import dev.aldis.topcontrol.ffi.Input
import dev.aldis.topcontrol.ffi.Output
import dev.aldis.topcontrol.ffi.PeqPreset
import dev.aldis.topcontrol.ffi.SettingOutcome
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.VolumeOutcome

// What SessionOwner needs from Android, as small interfaces, so the owner is
// plain Kotlin and its state machine runs in JVM unit tests. The Android
// implementations live in the usb package.

/** A DAC on the bus. [name] is its USB device path, which is new on every attach. */
data class DacTarget(val name: String)

/** Finding the DAC and asking for USB permission. */
interface UsbGate {
    /** The attached DAC, looked up through UsbManager, or null. */
    fun find(): DacTarget?

    fun hasPermission(target: DacTarget): Boolean

    /** Shows the system dialog. The answer comes back as [SessionOwner.onPermissionResult]. */
    fun requestPermission(target: DacTarget)
}

/** Callbacks from one open link. They may come from any thread. */
interface LinkEvents {
    fun onChanged(state: DeviceState)

    /** The link is gone (USB read failure, heartbeat death, shutdown). */
    fun onLost(reason: String)
}

/** One open USB connection to the DAC with its Rust `Device`. Single use. */
interface DacLink {
    /** Handshake and first settings read. Blocks. */
    fun connect(): DeviceState

    fun volumeStep(steps: Int, limits: VolumeLimits): VolumeOutcome

    fun setVolumeDb(db: Double, limits: VolumeLimits): VolumeOutcome

    fun setMuted(muted: Boolean): SettingOutcome

    fun setPower(on: Boolean): SettingOutcome

    fun setInput(input: Input): SettingOutcome

    fun setOutput(output: Output): SettingOutcome

    fun setPeqPreset(preset: PeqPreset): SettingOutcome

    /** At least [db] quieter, not held by the floor; mute stays as it was. */
    fun lowerVolumeBy(db: Double): VolumeOutcome

    /** Ends the session and gives the USB interface back. Idempotent. */
    fun close()
}

fun interface LinkFactory {
    /** Opens and claims the DAC and starts its reader. Throws if it can't. */
    fun open(target: DacTarget, events: LinkEvents): DacLink
}

fun interface Cancelable {
    fun cancel()
}

/** A single thread that runs every SessionOwner state change in order. */
interface Scheduler {
    fun execute(task: () -> Unit)

    fun schedule(delayMs: Long, task: () -> Unit): Cancelable

    /** A monotonic clock in milliseconds. */
    fun now(): Long
}
