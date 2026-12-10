package dev.aldis.topcontrol.ui

import dev.aldis.topcontrol.ffi.DecodeMode
import dev.aldis.topcontrol.ffi.Input
import dev.aldis.topcontrol.ffi.Output
import dev.aldis.topcontrol.ffi.PeqPreset
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.session.Note
import dev.aldis.topcontrol.session.Phase
import dev.aldis.topcontrol.session.SessionView
import kotlin.math.roundToLong

// What the screen decides, as plain functions of the session's view, so the
// rules (which controls are enabled, when the volume reads as a warning,
// which options the DAC offers) are tested on the JVM. The Compose code
// only draws what these return.

/** The connection state the status area shows. */
enum class Status { NO_DEVICE, NEEDS_PERMISSION, CONNECTING, CONNECTED, STANDBY, DISCONNECTED }

fun statusOf(view: SessionView): Status = when (view.phase) {
    Phase.NO_DEVICE -> Status.NO_DEVICE
    Phase.NEEDS_PERMISSION -> Status.NEEDS_PERMISSION
    Phase.CONNECTING -> Status.CONNECTING
    Phase.DISCONNECTED -> Status.DISCONNECTED
    Phase.CONNECTED -> if (view.device?.powered == false) Status.STANDBY else Status.CONNECTED
}

/** Which controls respond. The bridge still refuses anything the DAC can't do. */
data class Enabled(
    /** The Connect button: a DAC is attached and no session is open. */
    val connect: Boolean,
    /** The slider and the step buttons. */
    val volume: Boolean,
    val mute: Boolean,
    /** Standby and Wake: the one control that works in standby. */
    val power: Boolean,
    /** Input, output and PEQ. */
    val choices: Boolean,
)

fun enabledFor(view: SessionView): Enabled {
    val status = statusOf(view)
    val live = status == Status.CONNECTED
    // In DAC mode the DAC fixes its level and refuses volume writes.
    val fixed = view.device?.decodeMode == DecodeMode.Dac
    return Enabled(
        connect = status == Status.NEEDS_PERMISSION || status == Status.DISCONNECTED,
        volume = live && !fixed,
        mute = live,
        power = live || status == Status.STANDBY,
        choices = live,
    )
}

/** What sits under the big volume number. */
enum class VolumeHint { NONE, NOT_CONNECTED, STANDBY, MUTED, OUTSIDE_LIMITS, FIXED_LEVEL }

/**
 * The volume readout. [db] is null with no device. [outside] turns the
 * number to the warning color; [hintIsWarning] does the same for the line
 * under it.
 */
data class VolumeReadout(val db: Double?, val outside: Boolean, val hint: VolumeHint) {
    val hintIsWarning: Boolean get() = hint == VolumeHint.STANDBY || hint == VolumeHint.MUTED || hint == VolumeHint.OUTSIDE_LIMITS
}

/** Within this of a limit still counts as inside it, as on the desktop. */
private const val LIMIT_TOLERANCE_DB = 0.01

/** Whether [db] is above the ceiling or below the floor. */
fun isOutsideLimits(db: Double, limits: VolumeLimits): Boolean =
    db > limits.ceilingDb + LIMIT_TOLERANCE_DB || db < limits.floorDb - LIMIT_TOLERANCE_DB

/**
 * The readout for [view]. [shownDb] is the level to show in place of the
 * DAC's own (the slider's drag, or a request not yet answered), or null.
 * The hint says the most important thing first, in the desktop app's order:
 * not connected, standby, muted, outside the limits, DAC mode.
 */
fun volumeReadout(view: SessionView, limits: VolumeLimits, shownDb: Double?): VolumeReadout {
    val device = view.device ?: return VolumeReadout(null, outside = false, hint = VolumeHint.NOT_CONNECTED)
    val db = shownDb ?: device.volumeDb
    val outside = isOutsideLimits(db, limits)
    val hint = when {
        !device.powered -> VolumeHint.STANDBY
        device.muted -> VolumeHint.MUTED
        outside -> VolumeHint.OUTSIDE_LIMITS
        device.decodeMode == DecodeMode.Dac -> VolumeHint.FIXED_LEVEL
        else -> VolumeHint.NONE
    }
    return VolumeReadout(db, outside, hint)
}

/**
 * The slider's latest request, [db], made when the newest note was number
 * [releaseSeq]. It is open until any newer note arrives. The session sends
 * only the newest setVolumeDb target (a request replaced before it ran
 * gets no note of its own), but the newest one always ends in a note: its
 * outcome, a refusal, a failure, or "not connected".
 */
data class PendingVolume(val db: Double, val releaseSeq: Long) {
    fun isOpen(noteSeq: Long): Boolean = noteSeq == releaseSeq
}

/** The pending request after the user releases the slider at [db]. */
fun requestVolume(db: Double, noteSeq: Long) = PendingVolume(db, noteSeq)

/**
 * The level the slider and readout show: the latest request until the
 * next note, then the DAC's own level. This keeps the thumb where the user
 * left it instead of jumping back while the write is in flight, and never
 * leaves it there after a refusal or a reconnect. With a second release
 * before the first answer, the first answer may show briefly before the
 * second.
 */
fun shownVolume(pending: PendingVolume?, noteSeq: Long): Double? =
    pending?.takeIf { it.isOpen(noteSeq) }?.db

/** The quietest and loudest levels on the DAC's volume scale, for the sliders. */
const val MIN_VOLUME_DB = -99.0
const val MAX_VOLUME_DB = 0.0

/** The DAC's volume scale: 0.5 dB steps down to -50 dB, 1 dB below, within [MIN_VOLUME_DB] to [MAX_VOLUME_DB]. */
fun snapToScale(db: Double): Double {
    val clamped = db.coerceIn(MIN_VOLUME_DB, MAX_VOLUME_DB)
    return if (clamped >= -50.0) (clamped * 2).roundToLong() / 2.0 else clamped.roundToLong().toDouble()
}

// The raw value of each option is its position: bit n of the DAC's option
// mask says option n is offered (the same as the desktop app's lists).
private val INPUTS = listOf(Input.Usb, Input.Optical, Input.Coaxial, Input.Bluetooth)
private val OUTPUTS = listOf(Output.Rca, Output.Trs, Output.Both)

// What bit n of the DAC's PEQ mask means isn't confirmed, so the mask isn't
// used (the desktop app doesn't either): all four presets are listed. The
// bridge only range-checks a preset, it doesn't check the mask, so a
// preset the DAC doesn't apply is sent and fails the write's readback.
private val PEQ_PRESETS = listOf(PeqPreset.Off, PeqPreset.Eq1, PeqPreset.Eq2, PeqPreset.Eq3)

private fun <T> offered(all: List<T>, mask: UInt, current: T): List<T> {
    val listed = all.filterIndexed { raw, option -> option == current || (mask and (1u shl raw)) != 0u }
    // A value this version doesn't know isn't in the list; it is still the setting.
    return if (current in all) listed else listed + current
}

/** The inputs the DAC offers, plus the current one even if the mask leaves it out or it is unknown. */
fun offeredInputs(current: Input, mask: UInt): List<Input> = offered(INPUTS, mask, current)

fun offeredOutputs(current: Output, mask: UInt): List<Output> = offered(OUTPUTS, mask, current)

fun peqPresets(current: PeqPreset): List<PeqPreset> = if (current in PEQ_PRESETS) PEQ_PRESETS else PEQ_PRESETS + current

/** Where a note shows, if anywhere. */
enum class NoteSpot { NONE, BRIEF, STATUS }

/**
 * Volume outcomes don't show: the readout already gives the level, and a
 * slider drag would announce several a second. Other outcomes of what the
 * user just did show briefly (a snackbar). The rest describe the
 * connection and stay in the status area while they hold.
 */
fun noteSpot(note: Note): NoteSpot = when (note) {
    is Note.Stepped -> NoteSpot.NONE
    is Note.SettingApplied, is Note.StepRefused, is Note.StepFailed -> NoteSpot.BRIEF
    is Note.ConnectFailed, is Note.Lost, Note.Unplugged, Note.PermissionDenied, Note.ClosedWhenIdle -> NoteSpot.STATUS
}

/** How a saved pair of limits compares with what the user asked for. */
enum class LimitsSaved { AS_ASKED, ADJUSTED }

fun limitsSavedAs(asked: VolumeLimits, stored: VolumeLimits): LimitsSaved =
    if (asked == stored) LimitsSaved.AS_ASKED else LimitsSaved.ADJUSTED

/**
 * [draft] with the ceiling of [suggested]. The draft's floor stays while it is
 * still at least 1 dB below that ceiling; otherwise (the DAC is at or just
 * above the floor, or below it) the floor comes from [suggested] as well, since
 * saving would squeeze a floor that close into a 1 dB window.
 */
fun withCeilingOf(draft: VolumeLimits, suggested: VolumeLimits): VolumeLimits =
    draft.copy(
        floorDb = if (draft.floorDb <= suggested.ceilingDb - MIN_LIMIT_GAP_DB) draft.floorDb else suggested.floorDb,
        ceilingDb = suggested.ceilingDb,
    )

/**
 * The jump limit number the user typed, if it is a number in [range]
 * (`jumpLimitRangeDb()`, 1 to 30 dB); null otherwise. The bridge snaps it to 0.5 dB on save.
 */
fun parseJumpDb(text: String, range: ClosedFloatingPointRange<Double>): Double? =
    text.trim().replace(',', '.').toDoubleOrNull()?.takeIf { it.isFinite() && it in range }

/** How the jump limit's number shows in its field: no ".0" for a whole number. */
fun jumpDbText(db: Double): String =
    if (db == Math.rint(db)) db.toLong().toString() else db.toString()

/** The closest the floor and ceiling can be (the bridge keeps them this far apart). */
private const val MIN_LIMIT_GAP_DB = 1.0
