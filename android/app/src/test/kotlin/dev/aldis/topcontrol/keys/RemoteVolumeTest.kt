package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.ffi.VolumeLimits
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Records what the bar was told. */
class FakeBar : VolumeBar {
    val calls = mutableListOf<String>()

    override fun install(max: Int, current: Int) {
        calls += "install $max $current"
    }

    override fun show(current: Int) {
        calls += "show $current"
    }
}

class RemoteVolumeTest {
    private val bar = FakeBar()
    private val remote = RemoteVolume(bar)
    private val limits = VolumeLimits(-60.0, -20.0)

    /** Before any volume is known, the bar sits at the floor. */
    @Test
    fun startsAtTheFloor() {
        remote.onLimits(limits)
        assertEquals(listOf("install 80 0"), bar.calls)
    }

    /** The bar follows the DAC's volume, including changes made on the DAC itself. */
    @Test
    fun followsTheVolume() {
        remote.onLimits(limits)
        remote.onVolume(-40.0)
        remote.onVolume(-33.5)
        assertEquals(listOf("install 80 0", "show 40", "show 53"), bar.calls)
    }

    /** A view with the same volume (a note changed, say) doesn't push the bar again. */
    @Test
    fun sameVolumeIsNotPushedAgain() {
        remote.onLimits(limits)
        remote.onVolume(-40.0)
        remote.onVolume(-40.0)
        assertEquals(listOf("install 80 0", "show 40"), bar.calls)
    }

    /** With no session open the bar keeps the last known volume, and a new scale is built around it. */
    @Test
    fun keepsTheLastKnownVolumeWhileClosed() {
        remote.onLimits(limits)
        remote.onVolume(-40.0)
        remote.onVolume(null)
        remote.onLimits(VolumeLimits(-70.0, -30.0))
        assertEquals(listOf("install 80 0", "show 40", "install 80 60"), bar.calls)
    }

    /** The same limits again don't put up a new bar. */
    @Test
    fun sameLimitsKeepTheBar() {
        remote.onLimits(limits)
        remote.onLimits(VolumeLimits(-60.0, -20.0))
        assertEquals(listOf("install 80 0"), bar.calls)
    }

    /** A volume known before the limits is shown when the bar goes up. */
    @Test
    fun volumeBeforeLimitsIsShownOnInstall() {
        remote.onVolume(-40.0)
        remote.onLimits(limits)
        assertEquals(listOf("install 80 40"), bar.calls)
    }

    /** A drag asks for the position's dB, and the bar is pushed again afterwards even if the DAC didn't move. */
    @Test
    fun dragAsksForItsLevelAndSnapsBack() {
        remote.onLimits(limits)
        remote.onVolume(-40.0)
        assertEquals(-55.0, remote.dragTo(10)!!, 0.0)
        remote.onVolume(-40.0)
        assertEquals(listOf("install 80 0", "show 40", "show 40"), bar.calls)
    }

    /** A drag whose session couldn't open (the next view has no volume) still snaps back to the last known volume. */
    @Test
    fun dragSnapsBackWithoutASession() {
        remote.onLimits(limits)
        remote.onVolume(-40.0)
        remote.dragTo(70)
        remote.onVolume(null)
        remote.onVolume(null)
        assertEquals(listOf("install 80 0", "show 40", "show 40"), bar.calls)
    }

    /** With no drag, a view without a volume leaves the bar alone. */
    @Test
    fun closedViewWithoutADragPushesNothing() {
        remote.onLimits(limits)
        remote.onVolume(-40.0)
        remote.onVolume(null)
        assertEquals(listOf("install 80 0", "show 40"), bar.calls)
    }

    /** A drag before the limits are known asks for nothing. */
    @Test
    fun dragBeforeTheLimitsAsksForNothing() {
        assertNull(remote.dragTo(10))
    }
}
