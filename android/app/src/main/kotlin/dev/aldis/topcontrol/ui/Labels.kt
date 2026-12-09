package dev.aldis.topcontrol.ui

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.ffi.Input
import dev.aldis.topcontrol.ffi.Output
import dev.aldis.topcontrol.ffi.PeqPreset
import dev.aldis.topcontrol.ffi.maxJumpDb
import dev.aldis.topcontrol.session.Note
import dev.aldis.topcontrol.session.SettingRequest

// The user-facing words for the bridge's enums and for the session's notes.
// All of them come from strings.xml.

@Composable
fun inputLabel(input: Input): String = when (input) {
    Input.Usb -> stringResource(R.string.input_usb)
    Input.Optical -> stringResource(R.string.input_optical)
    Input.Coaxial -> stringResource(R.string.input_coaxial)
    Input.Bluetooth -> stringResource(R.string.input_bluetooth)
    is Input.Unknown -> stringResource(R.string.unknown_option, input.raw)
}

@Composable
fun outputLabel(output: Output): String = when (output) {
    Output.Rca -> stringResource(R.string.output_rca)
    Output.Trs -> stringResource(R.string.output_trs)
    Output.Both -> stringResource(R.string.output_both)
    is Output.Unknown -> stringResource(R.string.unknown_option, output.raw)
}

@Composable
fun peqLabel(preset: PeqPreset): String = when (preset) {
    PeqPreset.Off -> stringResource(R.string.peq_off)
    PeqPreset.Eq1 -> stringResource(R.string.peq_eq1)
    PeqPreset.Eq2 -> stringResource(R.string.peq_eq2)
    PeqPreset.Eq3 -> stringResource(R.string.peq_eq3)
    is PeqPreset.Unknown -> stringResource(R.string.unknown_option, preset.raw)
}

/** The text of a note, for a snackbar or the status area. */
@Composable
fun noteText(note: Note): String = when (note) {
    is Note.Stepped -> {
        val db = note.outcome.volumeDb
        when (volumeNoteOf(note.outcome)) {
            VolumeNote.SET -> stringResource(R.string.note_volume_set, db)
            VolumeNote.UNCHANGED -> stringResource(R.string.note_volume_unchanged, db)
            VolumeNote.AT_CEILING -> stringResource(R.string.note_held_ceiling, db)
            VolumeNote.AT_FLOOR -> stringResource(R.string.note_held_floor, db)
            VolumeNote.JUMP_CUT -> stringResource(R.string.note_held_jump, maxJumpDb(), db)
        }
    }
    is Note.SettingApplied -> settingNote(note.request, note.sent)
    is Note.StepRefused -> stringResource(R.string.note_refused, note.reason)
    is Note.StepFailed -> stringResource(R.string.note_failed, note.reason)
    is Note.ConnectFailed -> stringResource(R.string.note_connect_failed, note.reason)
    is Note.Lost -> stringResource(R.string.note_lost, note.reason)
    Note.Unplugged -> stringResource(R.string.note_unplugged)
    Note.PermissionDenied -> stringResource(R.string.note_permission_denied)
    Note.ClosedWhenIdle -> stringResource(R.string.note_closed_when_idle)
}

@Composable
private fun settingNote(request: SettingRequest, sent: Boolean): String {
    if (!sent) return stringResource(R.string.note_already_set)
    return when (request) {
        is SettingRequest.Mute ->
            stringResource(if (request.muted) R.string.note_muted else R.string.note_unmuted)
        is SettingRequest.Power ->
            stringResource(if (request.on) R.string.note_awake else R.string.note_standby)
        is SettingRequest.SelectInput -> stringResource(R.string.note_input, inputLabel(request.input))
        is SettingRequest.SelectOutput -> stringResource(R.string.note_output, outputLabel(request.output))
        is SettingRequest.SelectPeq -> stringResource(R.string.note_peq, peqLabel(request.preset))
    }
}
