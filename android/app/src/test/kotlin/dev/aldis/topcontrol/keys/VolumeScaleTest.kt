package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.ffi.VolumeLimits
import org.junit.Assert.assertEquals
import org.junit.Test

class VolumeScaleTest {
    private val scale = VolumeScale(VolumeLimits(-60.0, -20.0))

    /** The bar runs from the floor at 0 to the ceiling at the top, one position per 0.5 dB. */
    @Test
    fun floorIsZeroAndCeilingIsTheTop() {
        assertEquals(80, scale.max)
        assertEquals(0, scale.positionOf(-60.0))
        assertEquals(40, scale.positionOf(-40.0))
        assertEquals(80, scale.positionOf(-20.0))
    }

    /** A volume between positions goes to the nearest one. */
    @Test
    fun roundsToTheNearestPosition() {
        assertEquals(40, scale.positionOf(-40.2))
        assertEquals(39, scale.positionOf(-40.3))
        assertEquals(40, scale.positionOf(-40.25))
    }

    /** A volume outside the limits (set on the DAC itself) shows at the bar's end. */
    @Test
    fun volumeOutsideTheLimitsIsHeldToTheEnds() {
        assertEquals(80, scale.positionOf(-5.0))
        assertEquals(0, scale.positionOf(-90.0))
    }

    /** Every position maps to a dB that maps back to it. */
    @Test
    fun positionsRoundTrip() {
        for (p in 0..scale.max) assertEquals(p, scale.positionOf(scale.dbAt(p)))
        assertEquals(-59.5, scale.dbAt(1), 0.0)
    }

    /** A position past either end asks for the floor or the ceiling, never beyond. */
    @Test
    fun dbIsHeldToTheLimits() {
        assertEquals(-60.0, scale.dbAt(-3), 0.0)
        assertEquals(-20.0, scale.dbAt(200), 0.0)
    }

    /** With limits off the 0.5 dB grid the top position still asks for no more than the ceiling. */
    @Test
    fun topPositionNeverAsksAboveTheCeiling() {
        val odd = VolumeScale(VolumeLimits(-60.0, -58.75))
        assertEquals(-58.75, odd.dbAt(odd.max), 0.0)
    }

    /** Limits with no room between them still give a bar with a top. */
    @Test
    fun barIsNeverEmpty() {
        assertEquals(1, VolumeScale(VolumeLimits(-40.0, -40.0)).max)
    }
}
