package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.ffi.VolumeLimits

/** The system volume bar (a remote absolute `VolumeProvider`), as [RemoteVolume] drives it. */
interface VolumeBar {
    /** Puts up a new bar with this scale. A provider's max is fixed, so a new scale needs a new provider. */
    fun install(max: Int, current: Int)

    /** Moves the bar. */
    fun show(current: Int)
}

/**
 * What the system volume bar shows: the DAC's real volume on a [VolumeScale]
 * from the user's limits. Main thread only.
 *
 * The bar keeps the last known volume while no session is open (the view
 * then has no device state); the next open's settings read refreshes it.
 * Before any volume is known it sits at the floor.
 */
class RemoteVolume(private val bar: VolumeBar) {
    private var scale: VolumeScale? = null
    private var lastDb: Double? = null
    private var shown = -1

    /** The user's limits. A change puts up a bar with the new scale. */
    fun onLimits(limits: VolumeLimits) {
        if (scale?.limits == limits) return
        val s = VolumeScale(limits)
        scale = s
        shown = lastDb?.let(s::positionOf) ?: 0
        bar.install(s.max, shown)
    }

    /** The DAC's volume from the latest view, or null when no session is open. */
    fun onVolume(db: Double?) {
        if (db == null) {
            // No session (the drag's open failed, say): a drag still snaps
            // back to the last known volume.
            val s = scale
            if (s != null && shown == -1) {
                shown = lastDb?.let(s::positionOf) ?: 0
                bar.show(shown)
            }
            return
        }
        lastDb = db
        val s = scale ?: return
        val position = s.positionOf(db)
        if (position == shown) return
        shown = position
        bar.show(position)
    }

    /**
     * The dB target for a bar position the user dragged to, or null before
     * the limits are known. The next view after it pushes the bar even if
     * nothing changed: the DAC's volume when it has one, else the last
     * known one. So a refused or clamped drag snaps back, and so does one
     * whose session couldn't open.
     */
    fun dragTo(position: Int): Double? {
        val s = scale ?: return null
        shown = -1
        return s.dbAt(position)
    }
}
