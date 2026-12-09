package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.session.Phase
import dev.aldis.topcontrol.session.SessionView

/**
 * How the session's views and the app's visibility drive the bar, the
 * service switch and the media-volume hold. Main thread only.
 *
 * The hold only hears about phase changes, because its route needs the
 * DAC attached and permitted; that's how a permission grant or an attach
 * starts a route session. Sessions opening and closing, and the app
 * coming to the front, are not chances to raise media volume again.
 */
class KeysWiring(
    private val remote: RemoteVolume,
    private val switch: ServiceSwitch,
    private val hold: MediaVolumeHold,
) {
    private var lastPhase: Phase? = null

    fun onView(view: SessionView) {
        remote.onVolume(view.device?.volumeDb)
        switch.onPhase(view.phase)
        if (view.phase != lastPhase) {
            lastPhase = view.phase
            hold.onAudioChanged()
        }
    }

    fun onVisible(visible: Boolean) = switch.onVisible(visible)
}
