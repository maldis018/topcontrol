package dev.aldis.topcontrol.keys

import android.view.KeyEvent
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.session.FakeScheduler
import dev.aldis.topcontrol.session.Note
import dev.aldis.topcontrol.session.Phase
import dev.aldis.topcontrol.session.SessionView
import dev.aldis.topcontrol.session.state
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class KeysWiringTest {
    private val media = FakeMediaVolume()
    private val dac = FakeDac()
    private val scheduler = FakeScheduler()
    private val hold = MediaVolumeHold(media, dac, scheduler) {}
    private val starts = mutableListOf<String>()
    private val switch = ServiceSwitch(start = { starts += "start" }, stop = { starts += "stop" })
    private val bar = FakeBar()
    private val remote = RemoteVolume(bar)
    private val released = mutableListOf<String>()
    private val wiring = KeysWiring(remote, switch, hold) { released += it }

    @Before
    fun setUp() {
        remote.onLimits(VolumeLimits(-60.0, -20.0))
        // The DAC is attached but not permitted until the grant.
        media.ready = false
    }

    private fun view(phase: Phase, volumeDb: Double? = null) =
        wiring.onView(SessionView(phase, device = volumeDb?.let(::state)))

    private fun failedOpen(seq: Long) =
        wiring.onView(SessionView(Phase.DISCONNECTED, note = Note.ConnectFailed("timed out"), noteSeq = seq))

    /** A permission grant (the attach becoming usable) is the one try; reopening sessions and showing the app add none. */
    @Test
    fun onlyTheRouteAppearingTriesARaise() {
        view(Phase.NEEDS_PERMISSION)
        media.ready = true
        view(Phase.CONNECTED, -30.0)
        assertEquals(1, dac.lowerings.size)
        dac.answer(-30.0, -46.0)
        scheduler.drain()
        media.level = 12
        view(Phase.DISCONNECTED)
        view(Phase.CONNECTED, -40.0)
        wiring.onVisible(false)
        wiring.onVisible(true)
        view(Phase.DISCONNECTED)
        view(Phase.CONNECTED, -41.0)
        assertEquals(1, dac.lowerings.size)
    }

    /** Views drive the bar and the service switch. */
    @Test
    fun viewsDriveTheBarAndTheService() {
        wiring.onVisible(true)
        view(Phase.CONNECTED, -40.0)
        assertEquals(listOf("start"), starts)
        assertEquals("show 40", bar.calls.last())
        view(Phase.NO_DEVICE)
        assertEquals(listOf("start", "stop"), starts)
    }

    /** Opens that keep failing give the keys back to Android and say why, so the phone's own volume works again. */
    @Test
    fun failingOpensReleaseTheKeys() {
        wiring.onVisible(true)
        view(Phase.CONNECTED, -40.0)
        failedOpen(1)
        assertEquals(listOf("start"), starts)
        failedOpen(2)
        assertEquals(listOf("start", "stop"), starts)
        assertEquals(listOf("timed out"), released)
    }

    /** Released keys stay with Android in front too, until an open works or the DAC is plugged in again. */
    @Test
    fun releasedUntilAWorkingOpenOrAReplug() {
        wiring.onVisible(true)
        view(Phase.CONNECTED, -40.0)
        assertFalse(wiring.released)
        failedOpen(1)
        failedOpen(2)
        assertTrue(wiring.released)
        view(Phase.DISCONNECTED)
        assertTrue(wiring.released)
        view(Phase.CONNECTED, -40.0)
        assertFalse(wiring.released)
        failedOpen(3)
        failedOpen(4)
        view(Phase.NO_DEVICE)
        assertFalse(wiring.released)
    }

    /**
     * The wiring's volume keys follow the release: after two failed opens a
     * press in front isn't taken and one reaching the remote provider goes
     * to media volume, with media still routed to the DAC; a working open
     * gives the keys back, still only while media's route is the DAC.
     */
    @Test
    fun releasedKeysAreLeftToAndroid() {
        val writes = FakeWrites()
        var onDac = true
        val keys = wiring.volumeKeys(writes, { onDac }) { writes.calls += "media $it" }
        wiring.onVisible(true)
        view(Phase.CONNECTED, -40.0)
        failedOpen(1)
        failedOpen(2)
        assertFalse(keys.onKey(KeyEvent.KEYCODE_VOLUME_DOWN, KeyEvent.ACTION_DOWN))
        keys.onAdjustVolume(-1)
        assertEquals(listOf("media -1"), writes.calls)
        view(Phase.CONNECTED, -40.0)
        assertTrue(keys.onKey(KeyEvent.KEYCODE_VOLUME_DOWN, KeyEvent.ACTION_DOWN))
        assertEquals(listOf("media -1", "step -1"), writes.calls)
        onDac = false
        assertFalse(keys.onKey(KeyEvent.KEYCODE_VOLUME_DOWN, KeyEvent.ACTION_DOWN))
    }

    /** An open that works between two failures starts the count again. */
    @Test
    fun aWorkingOpenResetsTheCount() {
        wiring.onVisible(true)
        view(Phase.CONNECTED, -40.0)
        failedOpen(1)
        view(Phase.CONNECTED, -40.0)
        failedOpen(2)
        assertEquals(listOf("start"), starts)
        assertEquals(emptyList<String>(), released)
    }

    /** The same failure seen in two views (a volume change, say) counts once. */
    @Test
    fun oneFailureCountsOnce() {
        wiring.onVisible(true)
        view(Phase.CONNECTED, -40.0)
        failedOpen(1)
        failedOpen(1)
        assertEquals(emptyList<String>(), released)
    }
}
