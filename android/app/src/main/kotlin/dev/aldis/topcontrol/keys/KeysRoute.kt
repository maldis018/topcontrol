package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.session.Cancelable
import dev.aldis.topcontrol.session.Scheduler

/** One look at where media is, from [DacRoute.sample]. */
enum class RouteSample {
    /** No DAC attached and permitted. */
    NO_DAC,

    /** Media's route is the DAC (or, before Android 13, the DAC is attached). */
    ON_DAC,

    /** Media's route is another device (the speaker, Bluetooth), playing or not. */
    ELSEWHERE,
}

/**
 * Whether the volume keys go to the DAC ([onDac]), from samples of where
 * media is. Main thread only.
 *
 * - The DAC going away takes the keys away at once, and media's route
 *   being the DAC gives them back at once. Nothing else gives them to the
 *   DAC: media routed elsewhere never does, playing or not.
 * - Media's route being another device, playing or idle, takes them once
 *   it has stayed there for [RELEASE_AFTER_MS] (checked again then), so a
 *   flap (a track change, a route blip) doesn't. Idle counts too: with
 *   music paused and Bluetooth earbuds connected, the keys go to the
 *   earbuds, not to a silent DAC. That holds in front as in the
 *   background: with media on Bluetooth and the app on top, the keys move
 *   the Bluetooth volume.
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
        /** How long media's route must stay elsewhere before the keys go to the phone. */
        const val RELEASE_AFTER_MS = 2_000L
    }

    var onDac = false
        private set

    private var release: Cancelable? = null

    /** Looks again; true when the keys go to the DAC. */
    fun recheck(): Boolean {
        when (sample()) {
            RouteSample.NO_DAC -> settle(false)
            RouteSample.ON_DAC -> settle(true)
            RouteSample.ELSEWHERE ->
                if (release == null) {
                    release = scheduler.schedule(RELEASE_AFTER_MS) {
                        release = null
                        if (sample() != RouteSample.ON_DAC) set(false)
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
