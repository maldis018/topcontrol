package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.session.FakeScheduler
import org.junit.Assert.assertEquals
import org.junit.Test

class ReasserterTest {
    private val scheduler = FakeScheduler()
    private val states = mutableListOf<String>()
    private val reasserter = Reasserter(scheduler) { states += if (it) "PLAYING" else "PAUSED" }

    /** A re-assert is PAUSED at once, then PLAYING after the gap. */
    @Test
    fun reassertIsPausedThenPlaying() {
        reasserter.reassert()
        assertEquals(listOf("PAUSED"), states)
        scheduler.advance(Reasserter.GAP_MS - 1)
        assertEquals(listOf("PAUSED"), states)
        scheduler.advance(1)
        assertEquals(listOf("PAUSED", "PLAYING"), states)
    }

    /** A burst of playback changes re-asserts once, DEBOUNCE_MS after the last of them. */
    @Test
    fun playbackChangesAreDebounced() {
        reasserter.onPlaybackChanged()
        scheduler.advance(300)
        reasserter.onPlaybackChanged()
        scheduler.advance(300)
        reasserter.onPlaybackChanged()
        scheduler.advance(Reasserter.DEBOUNCE_MS - 1)
        assertEquals(emptyList<String>(), states)
        scheduler.advance(1 + Reasserter.GAP_MS)
        assertEquals(listOf("PAUSED", "PLAYING"), states)
    }

    /** A second re-assert during the gap ends in one PLAYING, not two. */
    @Test
    fun reassertDuringTheGapPlaysOnce() {
        reasserter.reassert()
        scheduler.advance(50)
        reasserter.reassert()
        scheduler.advance(Reasserter.GAP_MS * 2)
        assertEquals(listOf("PAUSED", "PAUSED", "PLAYING"), states)
    }

    /** After stop, nothing pending runs and nothing new starts. */
    @Test
    fun stopCancelsEverything() {
        reasserter.reassert()
        reasserter.onPlaybackChanged()
        reasserter.stop()
        reasserter.onPlaybackChanged()
        reasserter.reassert()
        scheduler.advance(Reasserter.DEBOUNCE_MS * 2)
        assertEquals(listOf("PAUSED"), states)
    }
}
