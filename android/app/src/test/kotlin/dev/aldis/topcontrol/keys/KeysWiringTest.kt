package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.session.FakeScheduler
import dev.aldis.topcontrol.session.Phase
import dev.aldis.topcontrol.session.SessionView
import dev.aldis.topcontrol.session.state
import org.junit.Assert.assertEquals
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
    private val wiring = KeysWiring(remote, switch, hold)

    @Before
    fun setUp() {
        remote.onLimits(VolumeLimits(-60.0, -20.0))
        // The DAC is attached but not permitted until the grant.
        media.ready = false
    }

    private fun view(phase: Phase, volumeDb: Double? = null) =
        wiring.onView(SessionView(phase, device = volumeDb?.let(::state)))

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
}
