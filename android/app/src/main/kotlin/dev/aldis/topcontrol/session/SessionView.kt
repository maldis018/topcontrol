package dev.aldis.topcontrol.session

import dev.aldis.topcontrol.ffi.DeviceState
import dev.aldis.topcontrol.ffi.Input
import dev.aldis.topcontrol.ffi.Output
import dev.aldis.topcontrol.ffi.PeqPreset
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

/** A setting the screen asked the DAC to change. */
sealed interface SettingRequest {
    data class Mute(val muted: Boolean) : SettingRequest

    /** [on] false is standby. */
    data class Power(val on: Boolean) : SettingRequest

    data class SelectInput(val input: Input) : SettingRequest

    data class SelectOutput(val output: Output) : SettingRequest

    data class SelectPeq(val preset: PeqPreset) : SettingRequest
}

/** The last thing that happened, for the screen to explain. */
sealed interface Note {
    /**
     * A volume step or a set-to-level finished. [VolumeOutcome.sent] is
     * false when nothing was written, and [VolumeOutcome.limited] says
     * which limit cut the request short.
     */
    data class Stepped(val outcome: VolumeOutcome) : Note

    /** A setting write finished. [sent] is false when the DAC already had the value. */
    data class SettingApplied(val request: SettingRequest, val sent: Boolean) : Note

    /** Rust refused a volume or setting write (jump guard, ceiling, mute first, option mask). */
    data class StepRefused(val reason: String) : Note

    /** A volume or setting write failed, or there was no session to send it on. */
    data class StepFailed(val reason: String) : Note

    data class ConnectFailed(val reason: String) : Note

    data class Lost(val reason: String) : Note

    /** The DAC was unplugged (it may first have shown up as a failed transfer). */
    data object Unplugged : Note

    data object PermissionDenied : Note

    data object ClosedWhenIdle : Note
}

/**
 * What the screen shows. [device] is the DAC's latest state, and is only set
 * while connected.
 *
 * [noteSeq] goes up by one whenever the [note] instance changes: a new note,
 * even an equal one, or the note being cleared. It never goes down, not even
 * across a reconnect. A screen can show each outcome once and tell which
 * requests have been answered: a `StateFlow` drops a view equal to the last,
 * and an operation that repeats its outcome (the same refusal twice) would
 * otherwise go unseen. The same singleton note twice in a row (such as
 * [Note.Unplugged]) is one instance and doesn't count again.
 */
data class SessionView(
    val phase: Phase = Phase.NO_DEVICE,
    val device: DeviceState? = null,
    val note: Note? = null,
    val noteSeq: Long = 0,
)
