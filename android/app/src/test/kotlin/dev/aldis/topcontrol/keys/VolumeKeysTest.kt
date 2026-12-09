package dev.aldis.topcontrol.keys

import android.view.KeyEvent
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.session.Phase
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** Records the writes the keys asked for. */
class FakeWrites : VolumeWrites {
    val calls = mutableListOf<String>()

    override fun volumeStep(steps: Int) {
        calls += "step $steps"
    }

    override fun setVolumeDb(db: Double) {
        calls += "volume $db"
    }
}

class VolumeKeysTest {
    private val writes = FakeWrites()
    private val remote = RemoteVolume(FakeBar())
    private var phase = Phase.CONNECTED
    private val keys = VolumeKeys(writes, remote) { phase }

    @Before
    fun setUp() {
        remote.onLimits(VolumeLimits(-60.0, -20.0))
    }

    private fun press(keyCode: Int): Pair<Boolean, Boolean> =
        keys.onKey(keyCode, KeyEvent.ACTION_DOWN) to keys.onKey(keyCode, KeyEvent.ACTION_UP)

    /** In front, volume up and down are one step each, and both halves of the press are consumed. */
    @Test
    fun foregroundPressesStepAndAreConsumed() {
        assertEquals(true to true, press(KeyEvent.KEYCODE_VOLUME_UP))
        assertEquals(true to true, press(KeyEvent.KEYCODE_VOLUME_DOWN))
        assertEquals(listOf("step 1", "step -1"), writes.calls)
    }

    /** A held key's repeats are presses too. */
    @Test
    fun repeatsArePresses() {
        repeat(3) { keys.onKey(KeyEvent.KEYCODE_VOLUME_DOWN, KeyEvent.ACTION_DOWN) }
        assertEquals(3, writes.calls.size)
    }

    /** With the session closed when idle, a press still goes to the DAC (the session reopens for it). */
    @Test
    fun closedSessionStillTakesTheKeys() {
        phase = Phase.DISCONNECTED
        assertEquals(true to true, press(KeyEvent.KEYCODE_VOLUME_UP))
        assertEquals(listOf("step 1"), writes.calls)
    }

    /** With no DAC, or no permission for it, the keys are left to the phone's own volume. */
    @Test
    fun withoutADacTheKeysAreNotTaken() {
        for (p in listOf(Phase.NO_DEVICE, Phase.NEEDS_PERMISSION)) {
            phase = p
            assertEquals(false to false, press(KeyEvent.KEYCODE_VOLUME_UP))
        }
        assertTrue(writes.calls.isEmpty())
    }

    /** Other keys are never taken. */
    @Test
    fun otherKeysAreNotTaken() {
        assertFalse(keys.onKey(KeyEvent.KEYCODE_VOLUME_MUTE, KeyEvent.ACTION_DOWN))
        assertFalse(keys.onKey(KeyEvent.KEYCODE_BACK, KeyEvent.ACTION_DOWN))
        assertTrue(writes.calls.isEmpty())
    }

    /** In the background a press arrives as +1 or -1 and then 0 on key up; only the first is a step. */
    @Test
    fun backgroundPressIsOneStep() {
        keys.onAdjustVolume(1)
        keys.onAdjustVolume(0)
        keys.onAdjustVolume(-1)
        keys.onAdjustVolume(0)
        assertEquals(listOf("step 1", "step -1"), writes.calls)
    }

    /** Any other direction (the mute ones) is not a step. */
    @Test
    fun otherDirectionsAreIgnored() {
        for (d in listOf(-100, 100, 101, 2, -2)) keys.onAdjustVolume(d)
        assertTrue(writes.calls.isEmpty())
    }

    /** A bar drag asks for the position's level through setVolumeDb. */
    @Test
    fun dragAsksForTheLevel() {
        keys.onSetVolumeTo(70)
        assertEquals(listOf("volume -25.0"), writes.calls)
    }
}
