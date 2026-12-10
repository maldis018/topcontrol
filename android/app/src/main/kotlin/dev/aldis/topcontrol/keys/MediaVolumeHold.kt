package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.ffi.VolumeOutcome
import dev.aldis.topcontrol.session.Scheduler
import dev.aldis.topcontrol.session.SessionOwner

/** Android's media volume (STREAM_MUSIC) on the current output, as the hold needs it. */
interface MediaVolume {
    /** The E50 II is attached and the app has USB permission for it. */
    fun dacReady(): Boolean

    /**
     * True only when media is playing out to the E50 II over USB (see
     * [DacRoute]). False for the speaker, Bluetooth and anything else,
     * whenever it can't be told, and whenever [dacReady] is false.
     */
    fun routeIsDac(): Boolean

    /**
     * The app's window has input focus. Some phones (OxygenOS) only let an
     * app change media volume then, so a raise without focus that has no
     * effect says nothing about later tries with it.
     */
    fun appFocused(): Boolean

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

    /**
     * SessionOwner.restoreVolumeDb: held to the ceiling and the jump guard
     * by the bridge, and raised to the floor if below it. [done] gets the
     * write's confirmed outcome, or null when none was made; it may run on
     * any thread.
     */
    fun setTo(db: Double, done: (VolumeOutcome?) -> Unit)

    /** The user's floor now. */
    fun floorDb(): Double
}

/** Where the media-volume hold stands, for the notice and the help text. */
enum class HoldStatus {
    /** No DAC attached, or media isn't going to it; the hold does nothing. */
    OFF_ROUTE,

    /** Media volume is at its maximum on the E50 II route. */
    AT_MAX,

    /** Lowering the DAC before raising media volume. */
    RAISING,

    /** Below the maximum after this attach's one try (the user or Android lowered it since). */
    BELOW_MAX,

    /** Media volume only rose part of the way (Android or the phone held it). */
    SYSTEM_HELD,

    /** Setting media volume had no effect at all, with the app in focus (refused by Android or the phone). Not tried again until the app restarts. */
    UNSUPPORTED,

    /** Setting media volume had no effect while the app didn't have focus (in the background, or under a dialog). Tried once more when it gets focus. */
    NOT_FOCUSED,

    /** The DAC couldn't be lowered first (or the result didn't cover the raise), so media volume was left alone. */
    NOT_LOWERED,

    /** Media volume or the output changed while the DAC was being lowered; media volume was left alone and the DAC turned back up. */
    INTERRUPTED,

    /** Android didn't give a usable dB figure for the raise, so media volume was left alone. */
    UNMEASURED,

    /** Android reports a fixed volume here; there's nothing to hold. */
    FIXED,
}

/**
 * Puts Android's media volume at its maximum once per DAC attach, so the
 * DAC's own volume is the only volume control (as on the desktop,
 * docs/gui-design.md).
 *
 * Hearing safety, the desktop's rule: media volume is never raised before
 * the DAC has been lowered by at least the same amount in dB, confirmed by
 * the write's result. Raising media volume from 35% to 100% is about 27 dB
 * louder; with the DAC lowered first the level doesn't change. If the DAC
 * can't be lowered, or the dB figure isn't known, media volume is left
 * alone and the gain-staging guidance is shown.
 *
 * One try per attach: the first time the DAC is attached and permitted
 * with media playing to it, after a plug-in or after the app starts. Route
 * changes while it stays attached (Bluetooth coming and going), and any
 * drop below the maximum (the user, an OEM slider, sound dose), are left
 * alone until the DAC is plugged in again.
 *
 * Android's own limits win. The raise is asked for with no flags. If media
 * volume ends below the maximum, the hold replaces the held request with
 * the index it got, so no raise is left pending for later, and turns the
 * DAC back up by what media volume didn't rise. If the raise had no effect
 * at all with the app in focus (some phones refuse volume changes from
 * apps; safe volume also refuses outright), it isn't tried again until the
 * app restarts, so the DAC isn't lowered and restored on every plug-in.
 * OxygenOS only allows the change while the app has focus, so a raise
 * with no effect without focus (plugged in with the app in the background,
 * or under the notification-permission dialog) is tried once more when the
 * app's window next gets focus with media playing to the DAC
 * ([onFocusGained]), once per attach.
 *
 * Keeping the level the same can leave the DAC below the user's floor
 * (lowerVolumeBy isn't held by it): media 145 to 160 took the DAC to
 * -63 dB under a -60 dB floor on the phone. That's kept, and
 * [onBelowFloor] tells the user, since the keys step up from there one
 * step at a time. The same goes for a restore that ends below the floor
 * (the jump guard stopped it short) or whose result isn't known.
 *
 * Main thread only; [main] brings the lowering's and the restore's
 * results back to it.
 */
class MediaVolumeHold(
    private val media: MediaVolume,
    private val dac: DacVolume,
    private val main: Scheduler,
    private val onBelowFloor: () -> Unit = {},
    private val onStatus: (HoldStatus) -> Unit,
) {
    companion object {
        private const val EPS_DB = 1e-6

        /** Below the maximum for a reason worth repeating while the DAC stays attached. */
        private val EXPLAINED = setOf(
            HoldStatus.SYSTEM_HELD,
            HoldStatus.NOT_LOWERED,
            HoldStatus.INTERRUPTED,
            HoldStatus.NOT_FOCUSED,
            HoldStatus.UNMEASURED,
        )
    }

    private var tried = false
    private var unsupported = false
    private var retryOnFocus = false
    private var focusRetried = false
    private var busy = false

    var status = HoldStatus.OFF_ROUTE
        private set

    /** Media volume, the output, or the DAC's attach or permission changed. */
    fun onAudioChanged() {
        if (!media.dacReady()) {
            // The attach ended; the next one gets its own try.
            tried = false
            retryOnFocus = false
            focusRetried = false
            set(HoldStatus.OFF_ROUTE)
            return
        }
        refresh()
        // A re-plug during a lowering takes that lowering as its try:
        // attempt() starts nothing while one runs.
        if (status != HoldStatus.OFF_ROUTE && !tried) {
            tried = true
            attempt()
        }
    }

    /**
     * The app's window got focus. After a raise that had no effect without
     * focus, this attach's try is made again: once per attach, and only
     * while media plays to the DAC (otherwise it waits for a later focus).
     */
    fun onFocusGained() {
        if (!retryOnFocus || !media.routeIsDac()) return
        retryOnFocus = false
        focusRetried = true
        tried = false
        set(HoldStatus.BELOW_MAX)
        onAudioChanged()
    }

    private fun refresh() {
        if (!media.routeIsDac()) {
            set(HoldStatus.OFF_ROUTE)
            return
        }
        if (busy) {
            set(HoldStatus.RAISING)
            return
        }
        set(
            when {
                media.isFixed() -> HoldStatus.FIXED
                media.index() >= media.maxIndex() -> HoldStatus.AT_MAX
                unsupported -> HoldStatus.UNSUPPORTED
                status in EXPLAINED -> status
                else -> HoldStatus.BELOW_MAX
            },
        )
    }

    private fun attempt() {
        // refresh() just ran: fixed, already at the maximum, unsupported, or
        // a lowering already running (RAISING) need nothing.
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
        // no lower than the index it was measured at. Otherwise give the
        // lowering back.
        if (!media.routeIsDac() || media.index() < from) {
            restore(lowered.outcome.volumeDb, deficit)
            set(HoldStatus.INTERRUPTED)
            refresh()
            return
        }
        val max = media.maxIndex()
        val focused = media.appFocused()
        media.setToMax()
        val reached = media.index()
        if (reached >= max) {
            set(HoldStatus.AT_MAX)
            noteIfBelowFloor(lowered.outcome.volumeDb)
            return
        }
        // Held below the maximum. With safe volume active, AudioService keeps
        // the raise as a pending command (SoundDoseHelper.mPendingVolumeCommand)
        // and applies it whenever the user confirms the warning, which could
        // be long after the DAC was turned back up. AudioService.setStreamVolume
        // calls SoundDoseHelper.invalidatePendingVolumeCommand() before its own
        // safe-volume check, so setting the index it got drops the held raise.
        media.setIndex(reached)
        if (reached <= from && focused) {
            unsupported = true
            set(HoldStatus.UNSUPPORTED)
        } else if (reached <= from) {
            // The one retry per attach; a retry that lost focus again isn't repeated.
            retryOnFocus = !focusRetried
            set(HoldStatus.NOT_FOCUSED)
        } else {
            set(HoldStatus.SYSTEM_HELD)
        }
        restore(lowered.outcome.volumeDb, media.dbAt(max) - media.dbAt(reached))
    }

    /**
     * Turns the DAC back up by [uncovered] dB, the part of the lowering
     * that media volume didn't make up, from the confirmed [lowered] level.
     * The DAC then ends at its old level less what media volume did rise,
     * never above it, since the lowering covered at least the whole
     * deficit. Skipped when the target is under the floor, where
     * setVolumeDb would go to the floor instead (louder than the target),
     * or isn't a number.
     *
     * The floor note goes by where the restore's write says the DAC ended,
     * not by the target: the jump guard can stop a raise short, and a
     * restore that failed leaves the DAC lowered.
     */
    private fun restore(lowered: Double, uncovered: Double) {
        val target = lowered + uncovered
        if (!(target >= dac.floorDb() - EPS_DB)) {
            noteIfBelowFloor(lowered)
            return
        }
        dac.setTo(target) { outcome -> main.execute { noteIfBelowFloor(outcome?.volumeDb) } }
    }

    /** Tells the user when the DAC ended below the floor, or may have: null (not known) counts as below. */
    private fun noteIfBelowFloor(dacDb: Double?) {
        if (dacDb == null || !(dacDb >= dac.floorDb() - EPS_DB)) onBelowFloor()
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
    HoldStatus.UNSUPPORTED -> R.string.keys_hold_unsupported
    HoldStatus.NOT_LOWERED -> R.string.keys_hold_not_lowered
    HoldStatus.INTERRUPTED -> R.string.keys_hold_interrupted
    HoldStatus.NOT_FOCUSED -> R.string.keys_hold_not_focused
    HoldStatus.UNMEASURED -> R.string.keys_hold_unmeasured
    HoldStatus.BELOW_MAX -> R.string.keys_hold_below_max
    HoldStatus.OFF_ROUTE, HoldStatus.AT_MAX, HoldStatus.RAISING, HoldStatus.FIXED -> null
}

/**
 * Whether the hold gave up, so the user should hear about it as it
 * happens. BELOW_MAX and RAISING pass on every raise and say nothing yet.
 */
fun HoldStatus.gaveUp(): Boolean = this in setOf(
    HoldStatus.SYSTEM_HELD,
    HoldStatus.UNSUPPORTED,
    HoldStatus.NOT_LOWERED,
    HoldStatus.INTERRUPTED,
    HoldStatus.UNMEASURED,
)
