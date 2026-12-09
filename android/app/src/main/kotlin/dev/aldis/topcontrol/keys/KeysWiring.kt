package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.session.Note
import dev.aldis.topcontrol.session.Phase
import dev.aldis.topcontrol.session.SessionView

/**
 * How the session's views and the app's visibility drive the bar, the
 * service switch and the media-volume hold. Main thread only.
 *
 * The hold hears about phase changes, because its one try per attach
 * needs the DAC attached and permitted; that's how a plug-in or a
 * permission grant starts one. Sessions opening and closing, and the app
 * coming to the front, are not chances to raise media volume again.
 *
 * Opens that keep failing ([MAX_OPEN_FAILURES] in a row) release the
 * keys: the service stops, so the phone's volume keys go back to Android
 * and the user can still turn something down. [onReleased] says why. The
 * app being shown again, or a re-plug, takes the keys back.
 */
class KeysWiring(
    private val remote: RemoteVolume,
    private val switch: ServiceSwitch,
    private val hold: MediaVolumeHold,
    private val onReleased: (String) -> Unit = {},
) {
    companion object {
        const val MAX_OPEN_FAILURES = 2
    }

    private var lastPhase: Phase? = null
    private var lastNoteSeq = -1L
    private var failedOpens = 0

    fun onView(view: SessionView) {
        remote.onVolume(view.device?.volumeDb)
        switch.onPhase(view.phase)
        if (view.phase != lastPhase) {
            lastPhase = view.phase
            hold.onAudioChanged()
        }
        if (view.phase == Phase.CONNECTED) failedOpens = 0
        val note = view.note
        if (view.noteSeq != lastNoteSeq) {
            lastNoteSeq = view.noteSeq
            if (note is Note.ConnectFailed && ++failedOpens >= MAX_OPEN_FAILURES) {
                failedOpens = 0
                switch.release()
                onReleased(note.reason)
            }
        }
    }

    fun onVisible(visible: Boolean) = switch.onVisible(visible)
}
