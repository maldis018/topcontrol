package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.session.Scheduler
import dev.aldis.topcontrol.session.SessionOwner

/** Android's media volume (STREAM_MUSIC) on the current output, as the hold needs it. */
interface MediaVolume {
    /**
     * True only when media is playing out to the E50 II over USB and the
     * app has USB permission for the DAC. False for the speaker,
     * headphones and anything else, and whenever it can't be told (before
     * Android 13 there's no public way to ask).
     */
    fun routeIsDac(): Boolean

    /** The volume is fixed on this device or route, so there's nothing to set. */
    fun isFixed(): Boolean

    fun index(): Int

    fun maxIndex(): Int

    /** The gain at [index] on the DAC route in dB, from Android's volume curve. Not finite when unknown or muted. */
    fun dbAt(index: Int): Double

    /** Asks for the maximum, with no flags: Android may refuse or hold it (safe volume, CSD) and warn. */
    fun setToMax()

    /** Sets [index], with no flags. Used to replace a raise Android is holding, so nothing is left pending. */
    fun setIndex(index: Int)
}

/** The DAC's volume, for the hold. The writes go through SessionOwner. */
interface DacVolume {
    /** SessionOwner.lowerVolumeBy. [done] may run on any thread. */
    fun lowerBy(db: Double, done: (SessionOwner.Lowered?) -> Unit)

    /** SessionOwner.setVolumeDb: held to the ceiling and the jump guard by the bridge, and raised to the floor if below it. */
    fun setTo(db: Double)

    /** The user's floor now. */
    fun floorDb(): Double
}

/** Where the media-volume hold stands, for the notice and the help text. */
enum class HoldStatus {
    /** Media isn't going to the E50 II (or that can't be told); the hold does nothing. */
    OFF_ROUTE,

    /** Media volume is at its maximum on the E50 II route. */
    AT_MAX,

    /** Lowering the DAC before raising media volume. */
    RAISING,

    /** Below the maximum after this route session's one try (the user or Android lowered it since). */
    BELOW_MAX,

    /** Android didn't let media volume reach the maximum (safe volume or sound dose). */
    SYSTEM_HELD,

    /** The DAC couldn't be lowered first (or the result didn't cover the raise), so media volume was left alone. */
    NOT_LOWERED,

    /** Android didn't give a usable dB figure for the raise, so media volume was left alone. */
    UNMEASURED,

    /** Android reports a fixed volume here; there's nothing to hold. */
    FIXED,
}

/**
 * Puts Android's media volume at its maximum when the E50 II becomes the
 * media output, so the DAC's own volume is the only volume control (as on
 * the desktop, docs/gui-design.md).
 *
 * Hearing safety, the desktop's rule: media volume is never raised before
 * the DAC has been lowered by at least the same amount in dB, confirmed by
 * the write's result. Raising media volume from 35% to 100% is about 27 dB
 * louder; with the DAC lowered first the level doesn't change. If the DAC
 * can't be lowered, or the dB figure isn't known, media volume is left
 * alone and the gain-staging guidance is shown.
 *
 * One try per route session, made when the E50 II route appears (media
 * plays to it, and the DAC is attached and permitted). After that, any
 * drop below the maximum (the user, an OEM slider, sound dose) is left
 * alone until the DAC is plugged in again.
 *
 * Android's own limits win. The raise is asked for with no flags; if safe
 * volume or sound dose keeps media volume below the maximum, the hold
 * replaces the held request with the index Android allowed, so no raise is
 * left pending for later, and turns the DAC back up by what media volume
 * didn't rise. Only the E50 II route is ever touched.
 *
 * Main thread only; [main] brings the lowering's result back to it.
 */
class MediaVolumeHold(
    private val media: MediaVolume,
    private val dac: DacVolume,
    private val main: Scheduler,
    private val onStatus: (HoldStatus) -> Unit,
) {
    companion object {
        private const val EPS_DB = 1e-6

        /** Below the maximum for a reason worth repeating until the route ends. */
        private val EXPLAINED = setOf(HoldStatus.SYSTEM_HELD, HoldStatus.NOT_LOWERED, HoldStatus.UNMEASURED)
    }

    private var onRoute = false
    private var busy = false

    var status = HoldStatus.OFF_ROUTE
        private set

    /**
     * Media volume, the output, or the DAC's attach or permission changed.
     * Updates the status. A route that just appeared gets its one try.
     */
    fun onAudioChanged() {
        val wasOnRoute = onRoute
        refresh()
        if (onRoute && !wasOnRoute) attempt()
    }

    private fun refresh() {
        onRoute = media.routeIsDac()
        if (!onRoute) {
            set(HoldStatus.OFF_ROUTE)
            return
        }
        if (busy) return
        set(
            when {
                media.isFixed() -> HoldStatus.FIXED
                media.index() >= media.maxIndex() -> HoldStatus.AT_MAX
                status in EXPLAINED -> status
                else -> HoldStatus.BELOW_MAX
            },
        )
    }

    private fun attempt() {
        // refresh() just ran: fixed or already at the maximum need nothing.
        if (status != HoldStatus.BELOW_MAX) return
        val from = media.index()
        val max = media.maxIndex()
        val deficit = media.dbAt(max) - media.dbAt(from)
        if (!deficit.isFinite() || deficit <= 0.0) {
            set(HoldStatus.UNMEASURED)
            return
        }
        busy = true
        set(HoldStatus.RAISING)
        dac.lowerBy(deficit) { lowered -> main.execute { finish(lowered, deficit, from) } }
    }

    private fun finish(lowered: SessionOwner.Lowered?, deficit: Double, from: Int) {
        busy = false
        if (lowered == null || !lowered.outcome.sent ||
            lowered.outcome.volumeDb > lowered.beforeDb - deficit + EPS_DB
        ) {
            set(HoldStatus.NOT_LOWERED)
            refresh()
            return
        }
        // Raise only what the lowering covered: still the E50 II, and from
        // no lower than the index it was measured at.
        if (!media.routeIsDac() || media.index() < from) {
            set(HoldStatus.BELOW_MAX)
            refresh()
            return
        }
        val max = media.maxIndex()
        media.setToMax()
        val reached = media.index()
        if (reached >= max) {
            set(HoldStatus.AT_MAX)
            return
        }
        // Android held the raise. With safe volume active, AudioService
        // keeps it as a pending command (SoundDoseHelper.mPendingVolumeCommand)
        // and applies it whenever the user confirms the warning, which could
        // be long after the DAC was turned back up. AudioService.setStreamVolume
        // calls SoundDoseHelper.invalidatePendingVolumeCommand() before its
        // own safe-volume check, so setting the index Android allowed drops
        // the held raise.
        media.setIndex(reached)
        set(HoldStatus.SYSTEM_HELD)
        restore(lowered.outcome.volumeDb, media.dbAt(max) - media.dbAt(reached))
    }

    /**
     * Turns the DAC back up by [uncovered] dB, the part of the lowering
     * that media volume didn't make up, from the [lowered] level. The DAC
     * then ends at its old level less what media volume did rise, never
     * above it, since the lowering covered at least the whole deficit.
     * Skipped when the target is under the floor, where setVolumeDb would
     * go to the floor instead (louder than the target), or isn't a number.
     */
    private fun restore(lowered: Double, uncovered: Double) {
        val target = lowered + uncovered
        if (!(target >= dac.floorDb() - EPS_DB)) return
        dac.setTo(target)
    }

    private fun set(next: HoldStatus) {
        if (next == status) return
        status = next
        onStatus(next)
    }
}

/** What to tell the user about [status] in the help text, or null when there's nothing to say. */
fun holdMessage(status: HoldStatus): Int? = when (status) {
    HoldStatus.SYSTEM_HELD -> R.string.keys_hold_system_held
    HoldStatus.NOT_LOWERED -> R.string.keys_hold_not_lowered
    HoldStatus.UNMEASURED -> R.string.keys_hold_unmeasured
    HoldStatus.BELOW_MAX -> R.string.keys_hold_below_max
    HoldStatus.OFF_ROUTE, HoldStatus.AT_MAX, HoldStatus.RAISING, HoldStatus.FIXED -> null
}

/**
 * Whether the hold gave up, so the user should hear about it as it
 * happens. BELOW_MAX and RAISING pass on every raise and say nothing yet.
 */
fun HoldStatus.gaveUp(): Boolean =
    this == HoldStatus.SYSTEM_HELD || this == HoldStatus.NOT_LOWERED || this == HoldStatus.UNMEASURED
