package dev.aldis.topcontrol.keys

import android.view.KeyEvent

/** The session's volume writes, as the keys and the volume bar use them. */
interface VolumeWrites {
    /** Guarded scale steps (SessionOwner.volumeStep). */
    fun volumeStep(steps: Int)

    /** A guarded absolute target (SessionOwner.setVolumeDb), clamped by the bridge. */
    fun setVolumeDb(db: Double)
}

/**
 * Routes the phone's volume keys and the system volume bar to the DAC.
 *
 * - In the foreground, the activity's `onKeyDown` and `onKeyUp` hand volume key
 *   events here ([onKey]).
 * - In the background, the media session's remote volume provider does
 *   ([onAdjustVolume] for presses, [onSetVolumeTo] for bar drags).
 *
 * The keys are the DAC's only while [keysOnDac] says so: [KeysRoute] with
 * the DAC attached and permitted and media's route the DAC (from Android
 * 13; before that, attached alone), and the keys not released after
 * failing opens ([KeysWiring.volumeKeys]). KeysRoute debounces a route
 * leaving the DAC: the keys stay with the DAC for up to
 * [KeysRoute.RELEASE_AFTER_MS] after media's route moves elsewhere,
 * playing or not, so a flap doesn't move them. Otherwise they're the
 * phone's: nothing is consumed in front, and a press that still reaches
 * the remote provider (the session not yet dropped after a route change)
 * goes to media volume through [elsewhere] instead of the DAC.
 *
 * Every press is [STEPS_PER_PRESS] guarded scale steps through the session,
 * so the floor, the ceiling and the jump guard apply. Nothing here computes
 * a value for the DAC: steps are counts, and a bar position becomes a dB
 * target that the bridge clamps.
 */
class VolumeKeys(
    private val writes: VolumeWrites,
    private val remote: RemoteVolume,
    private val keysOnDac: () -> Boolean,
    private val elsewhere: (direction: Int) -> Unit,
) {
    companion object {
        /**
         * Scale steps per press: 0.5 dB on the DAC's scale from -50 dB up
         * (where the default ceiling is), 1 dB below it. A constant for now,
         * so a setting can change it later.
         */
        const val STEPS_PER_PRESS = 1
    }

    /**
     * A key event while the app is in front. Volume up and down go to the
     * DAC and are consumed (down and up alike), so the system volume panel
     * doesn't move media volume as well. Otherwise nothing is consumed:
     * the keys keep working on the phone's own volume.
     */
    fun onKey(keyCode: Int, action: Int): Boolean {
        val direction = when (keyCode) {
            KeyEvent.KEYCODE_VOLUME_UP -> +1
            KeyEvent.KEYCODE_VOLUME_DOWN -> -1
            else -> return false
        }
        if (!keysOnDac()) return false
        // A held key repeats ACTION_DOWN; the session coalesces repeats.
        if (action == KeyEvent.ACTION_DOWN) writes.volumeStep(direction * STEPS_PER_PRESS)
        return true
    }

    /**
     * A press reaching the remote volume provider. Each press arrives as
     * +1 or -1 on key down and 0 (ADJUST_SAME) on key up; only the first
     * two are presses. The system drops the mute directions for remote
     * sessions before they get here.
     */
    fun onAdjustVolume(direction: Int) {
        if (direction != 1 && direction != -1) return
        if (keysOnDac()) writes.volumeStep(direction * STEPS_PER_PRESS) else elsewhere(direction)
    }

    /** A drag of the system volume bar to [position]. The session sends only the newest target. */
    fun onSetVolumeTo(position: Int) {
        if (!keysOnDac()) return
        remote.dragTo(position)?.let(writes::setVolumeDb)
    }
}
