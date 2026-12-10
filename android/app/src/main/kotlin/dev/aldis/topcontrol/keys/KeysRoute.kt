package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.session.Cancelable
import dev.aldis.topcontrol.session.Scheduler

/** One look at where media is, from [DacRoute.sample]. */
enum class RouteSample {
    /** No DAC attached and permitted. */
    NO_DAC,

    /** Media's route is the DAC (or, before Android 13, the DAC is attached). */
    ON_DAC,

    /** Media is playing, and not to the DAC. */
    PLAYING_ELSEWHERE,

    /** Media's route isn't the DAC, but nothing is playing (a pause, a track change). */
    IDLE_ELSEWHERE,
}

/**
 * Whether the volume keys go to the DAC ([onDac]), from samples of where
 * media is. Main thread only.
 *
 * - The DAC going away takes the keys away at once, and media's route
 *   being the DAC gives them back at once.
 * - Nothing playing ([RouteSample.IDLE_ELSEWHERE]) changes nothing, so a
 *   track change or a pause in the music app never takes the keys.
 * - Media playing to another device takes them only in the background,
 *   and only once it has gone on for [RELEASE_AFTER_MS] (checked again
 *   then), so a blip doesn't. While the app is visible the keys stay.
 *
 * This only decides where presses go and whether the keys' media session
 * is active. It never opens or closes the DAC's HID session.
 */
class KeysRoute(
    private val scheduler: Scheduler,
    private val sample: () -> RouteSample,
    private val onChange: (Boolean) -> Unit,
) {
    companion object {
        /** How long media must play elsewhere, with the app hidden, before the keys go to the phone. */
        const val RELEASE_AFTER_MS = 2_000L
    }

    var onDac = false
        private set

    private var visible = false
    private var release: Cancelable? = null

    fun onVisible(isVisible: Boolean) {
        visible = isVisible
        recheck()
    }

    /** Looks again; true when the keys go to the DAC. */
    fun recheck(): Boolean {
        when (sample()) {
            RouteSample.NO_DAC -> settle(false)
            RouteSample.ON_DAC -> settle(true)
            RouteSample.IDLE_ELSEWHERE -> cancelRelease()
            RouteSample.PLAYING_ELSEWHERE ->
                if (visible) {
                    cancelRelease()
                } else if (release == null) {
                    release = scheduler.schedule(RELEASE_AFTER_MS) {
                        release = null
                        // Showing the app cancels this, so only the route is checked again.
                        if (sample() == RouteSample.PLAYING_ELSEWHERE) set(false)
                    }
                }
        }
        return onDac
    }

    private fun settle(now: Boolean) {
        cancelRelease()
        set(now)
    }

    private fun cancelRelease() {
        release?.cancel()
        release = null
    }

    private fun set(now: Boolean) {
        if (now == onDac) return
        onDac = now
        onChange(now)
    }
}
