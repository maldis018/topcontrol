package dev.aldis.topcontrol.keys

/**
 * The app-wide [VolumeBar]: forwards to the media session's bar while the
 * keys service runs, and gives a bar that connects the current scale and
 * position at once. So [RemoteVolume] follows the DAC whether or not the
 * service is running. Main thread only.
 */
class BarSlot : VolumeBar {
    private var bar: VolumeBar? = null
    private var max = -1
    private var current = 0

    override fun install(max: Int, current: Int) {
        this.max = max
        this.current = current
        bar?.install(max, current)
    }

    override fun show(current: Int) {
        this.current = current
        bar?.show(current)
    }

    /** A service's bar, which replaces any other. */
    fun connect(next: VolumeBar) {
        bar = next
        if (max >= 0) next.install(max, current)
    }

    /** [old]'s service stopped. A newer service's bar stays connected. */
    fun disconnect(old: VolumeBar) {
        if (bar === old) bar = null
    }
}
