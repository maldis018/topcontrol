package dev.aldis.topcontrol.session

import dev.aldis.topcontrol.ffi.DeviceState
import dev.aldis.topcontrol.ffi.VolumeOutcome

/** Where the session is. */
enum class Phase {
    /** No DAC attached. */
    NO_DEVICE,

    /** A DAC is attached, but the app has no USB permission for it. */
    NEEDS_PERMISSION,

    /** Claiming the interface and running the handshake and first read. */
    CONNECTING,

    CONNECTED,

    /** A DAC is attached and no session is open: closed when idle, lost, or failed to open. */
    DISCONNECTED,
}

/** The last thing that happened, for the screen to explain. */
sealed interface Note {
    /** A volume step finished. [VolumeOutcome.sent] is false when a limit stopped it. */
    data class Stepped(val outcome: VolumeOutcome) : Note

    /** Rust refused the step (jump guard, ceiling, mute first). */
    data class StepRefused(val reason: String) : Note

    data class StepFailed(val reason: String) : Note

    data class ConnectFailed(val reason: String) : Note

    data class Lost(val reason: String) : Note

    /** The DAC was unplugged (it may first have shown up as a failed transfer). */
    data object Unplugged : Note

    data object PermissionDenied : Note

    data object ClosedWhenIdle : Note
}

/** What the screen shows. [device] is the DAC's latest state, and is only set while connected. */
data class SessionView(
    val phase: Phase = Phase.NO_DEVICE,
    val device: DeviceState? = null,
    val note: Note? = null,
)
