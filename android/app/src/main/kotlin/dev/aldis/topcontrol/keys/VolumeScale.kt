package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.ffi.VolumeLimits
import kotlin.math.floor
import kotlin.math.roundToInt

/**
 * The system volume bar's integer scale for the DAC: position 0 is the
 * user's floor and the top is the ceiling, one position per 0.5 dB, the
 * DAC's finest step. Below -50 dB the DAC only has whole dB, so there every
 * other position is a real level; the bridge snaps a request to the nearest
 * step and holds it within the limits, so a position in between is safe.
 *
 * This is only a display mapping. Nothing here is sent to the DAC: a bar
 * position becomes a dB target for `setVolumeDb`, which the bridge clamps to
 * the ceiling and the jump guard.
 *
 * [limits] are expected normalized (LimitsStore guarantees that).
 */
class VolumeScale(val limits: VolumeLimits) {
    companion object {
        const val GRID_DB = 0.5
    }

    /** The top position (the ceiling). At least 1, so the bar is never empty. */
    val max: Int = ((limits.ceilingDb - limits.floorDb) / GRID_DB).roundToInt().coerceAtLeast(1)

    /** The position for [db], rounded to the nearest one and held to the bar's ends. */
    fun positionOf(db: Double): Int = floor((db - limits.floorDb) / GRID_DB + 0.5).toInt().coerceIn(0, max)

    /** The dB a bar position stands for, held to the floor and ceiling. */
    fun dbAt(position: Int): Double =
        (limits.floorDb + position.coerceIn(0, max) * GRID_DB).coerceAtMost(limits.ceilingDb)
}
