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
 * keys, in front and in the background: the service stops, and
 * [released] makes the keys from [volumeKeys] leave presses to Android, so
 * the user can still turn something down. [onReleased] says why. A
 * working open (CONNECTED) or a re-plug takes the keys back; the
 * service also waits for the app to be shown again.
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

    /** The keys were given back to Android after failing opens; volume presses aren't taken. */
    var released = false
        private set

    fun onView(view: SessionView) {
        remote.onVolume(view.device?.volumeDb)
        switch.onPhase(view.phase)
        if (view.phase == Phase.CONNECTED || !view.phase.dacReady()) released = false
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
                released = true
                switch.release()
                onReleased(note.reason)
            }
        }
    }

    fun onVisible(visible: Boolean) = switch.onVisible(visible)

    /**
     * The volume keys, going to the DAC only while [route] says media is
     * there ([KeysRoute]) and the keys aren't [released]. While released,
     * a press in front isn't taken, and one reaching the remote provider
     * goes to [elsewhere] (media volume); the route isn't checked then.
     */
    fun volumeKeys(writes: VolumeWrites, route: () -> Boolean, elsewhere: (direction: Int) -> Unit) =
        VolumeKeys(writes, remote, { !released && route() }, elsewhere)
}
