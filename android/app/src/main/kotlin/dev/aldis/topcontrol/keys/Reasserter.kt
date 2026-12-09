package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.session.Cancelable
import dev.aldis.topcontrol.session.Scheduler

/** The media session's playback state, as the [Reasserter] sets it. */
fun interface PlaybackStateSink {
    /** PLAYING when true, PAUSED when false. */
    fun setPlaying(playing: Boolean)
}

/**
 * Keeps our media session the one the volume keys go to, as spike 2
 * proved: Android sends them to the most recently PLAYING session, so the
 * session goes PAUSED and then PLAYING ("re-assert"). Another app starting
 * or resuming playback moves it ahead, so every playback change
 * (AudioPlaybackCallback) re-asserts after [DEBOUNCE_MS] of quiet. The
 * session never plays audio and never requests audio focus, so this never
 * pauses the music app. Main thread only.
 *
 * The PLAYING state is a workaround: nothing of ours plays.
 */
class Reasserter(private val scheduler: Scheduler, private val sink: PlaybackStateSink) {
    companion object {
        /** Quiet time after a playback change before re-asserting (spike 2). */
        const val DEBOUNCE_MS = 500L

        /** Time between PAUSED and PLAYING, so the system sees a transition into PLAYING. */
        const val GAP_MS = 100L
    }

    private var debounce: Cancelable? = null
    private var gap: Cancelable? = null
    private var stopped = false

    /** PAUSED now, PLAYING [GAP_MS] later. */
    fun reassert() {
        if (stopped) return
        gap?.cancel()
        sink.setPlaying(false)
        gap = scheduler.schedule(GAP_MS) {
            gap = null
            sink.setPlaying(true)
        }
    }

    /** Some app's playback changed. Re-asserts once the changes have stopped for [DEBOUNCE_MS]. */
    fun onPlaybackChanged() {
        if (stopped) return
        debounce?.cancel()
        debounce = scheduler.schedule(DEBOUNCE_MS) {
            debounce = null
            reassert()
        }
    }

    /** The session is going away: nothing pending runs. */
    fun stop() {
        stopped = true
        debounce?.cancel()
        gap?.cancel()
        debounce = null
        gap = null
    }
}
