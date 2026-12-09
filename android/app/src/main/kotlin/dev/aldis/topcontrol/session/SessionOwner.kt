package dev.aldis.topcontrol.session

import dev.aldis.topcontrol.ffi.DeviceException
import dev.aldis.topcontrol.ffi.DeviceState
import dev.aldis.topcontrol.ffi.Input
import dev.aldis.topcontrol.ffi.Output
import dev.aldis.topcontrol.ffi.PeqPreset
import dev.aldis.topcontrol.ffi.SettingOutcome
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.VolumeOutcome
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Owns the one HID session with the DAC, separately from any activity.
 *
 * Opens a session while the app is visible and closes it [IDLE_CLOSE_MS]
 * after it stops being visible. A detach, a lost link or a failed open
 * leaves no link behind, so the next attach or visible start opens a new
 * one with a new `Device`.
 *
 * Threading: the public methods may be called from any thread and only post
 * to [scheduler]. Every state change, `connect` and every DAC write (volume
 * steps, volume levels and settings) run on that one thread, never the main
 * thread. [publish] is called on it too.
 *
 * Callbacks from a link carry the link's generation. Anything from a link
 * that isn't the current one (late events from an old `Device`, or the
 * Disconnected event our own close produces) is ignored.
 */
class SessionOwner(
    private val usb: UsbGate,
    private val links: LinkFactory,
    private val scheduler: Scheduler,
    private val limits: () -> VolumeLimits,
    private val publish: (SessionView) -> Unit,
    private val log: (String) -> Unit = {},
) {
    companion object {
        /** How long the session stays open after the app stops being visible. Phase B changes this. */
        const val IDLE_CLOSE_MS = 5_000L

        /**
         * How soon after a link ends a detach of its device counts as the
         * cause. An unplug's failed transfer and its broadcast arrive
         * milliseconds apart; a later unplug is the user recovering from
         * some other failure, whose reason stays on screen.
         */
        const val UNPLUG_MATCH_MS = 2_000L
    }

    // Session-thread state.
    private var visible = false
    private var link: DacLink? = null
    private var linkTarget: DacTarget? = null

    // The device of the link that ended last, and when, so a detach
    // broadcast that arrives just after the link failed is matched to it.
    private var endedTarget: DacTarget? = null
    private var endedAt = 0L
    private var generation = 0L
    private var liveGeneration = -1L
    private var idleClose: Cancelable? = null
    private var askedPermissionFor: DacTarget? = null
    private var view = SessionView()

    // Set on the caller's thread, so presses made while a step is queued or
    // running are dropped instead of piling up behind it.
    private val stepPending = AtomicBoolean(false)

    /** From the activity's onStart (true) and onStop (false). */
    fun setVisible(isVisible: Boolean) = scheduler.execute {
        visible = isVisible
        idleClose?.cancel()
        idleClose = null
        if (isVisible) {
            ensure(askPermission = true)
        } else if (link != null) {
            idleClose = scheduler.schedule(IDLE_CLOSE_MS) {
                idleClose = null
                end(Note.ClosedWhenIdle)
            }
        }
    }

    /**
     * An attach the user saw: the activity was started or re-delivered with
     * `USB_DEVICE_ATTACHED`, or the user tapped Connect. May ask for permission.
     */
    fun connect() = scheduler.execute {
        askedPermissionFor = null
        ensure(askPermission = true)
    }

    /**
     * The runtime attach broadcast. It never asks for permission: when the
     * app lacks it, the system is already showing its own "open with" dialog,
     * which comes back through [connect].
     */
    fun onAttached() = scheduler.execute { ensure(askPermission = false) }

    /**
     * The detach broadcast, with the device path it names. An unplug often
     * shows up first as a failed transfer that ends the link; when the
     * broadcast then names that link's device, the screen says the DAC was
     * unplugged instead of showing the transfer error.
     */
    fun onDetached(name: String?) = scheduler.execute {
        if (link != null && linkTarget?.name == name) {
            end(Note.Unplugged)
        } else if (link == null) {
            val causedIt = name != null && endedTarget?.name == name &&
                scheduler.now() - endedAt <= UNPLUG_MATCH_MS
            show(view.copy(phase = idlePhase(), note = if (causedIt) Note.Unplugged else view.note))
        }
    }

    /**
     * The permission dialog was answered. The broadcast's own result isn't
     * trusted (before Android 13 other apps can send it): permission is
     * checked again through UsbManager.
     */
    fun onPermissionResult() = scheduler.execute {
        if (!visible || link != null) return@execute
        val target = usb.find()
        when {
            target == null -> show(SessionView(Phase.NO_DEVICE))
            usb.hasPermission(target) -> open(target)
            else -> show(SessionView(Phase.NEEDS_PERMISSION, note = Note.PermissionDenied))
        }
    }

    /** One guarded volume step. Ignored while another step is queued or running. */
    fun volumeStep(steps: Int) {
        if (!stepPending.compareAndSet(false, true)) return
        scheduler.execute {
            try {
                applyStep(steps)
            } finally {
                stepPending.set(false)
            }
        }
    }

    /** Goes to [db], held within the limits and the jump guard by the bridge. */
    fun setVolumeDb(db: Double) = scheduler.execute { applySetVolumeDb(db) }

    fun setMuted(muted: Boolean) = scheduler.execute { applySetMuted(muted) }

    /** [on] false puts the DAC in standby. */
    fun setPower(on: Boolean) = scheduler.execute { applySetPower(on) }

    fun setInput(input: Input) = scheduler.execute { applySetInput(input) }

    fun setOutput(output: Output) = scheduler.execute { applySetOutput(output) }

    fun setPeqPreset(preset: PeqPreset) = scheduler.execute { applySetPeqPreset(preset) }

    // One apply function per operation, all on the session thread. Each
    // hands the bridge the current limits where it takes any, and the
    // bridge's guard decides; nothing here computes a value to send.

    private fun applyStep(steps: Int) = operate { l -> volumeDone(l.volumeStep(steps, limits())) }

    private fun applySetVolumeDb(db: Double) = operate { l -> volumeDone(l.setVolumeDb(db, limits())) }

    private fun applySetMuted(muted: Boolean) =
        operate { l -> settingDone(SettingRequest.Mute(muted), l.setMuted(muted)) }

    private fun applySetPower(on: Boolean) =
        operate { l -> settingDone(SettingRequest.Power(on), l.setPower(on)) }

    private fun applySetInput(input: Input) =
        operate { l -> settingDone(SettingRequest.SelectInput(input), l.setInput(input)) }

    private fun applySetOutput(output: Output) =
        operate { l -> settingDone(SettingRequest.SelectOutput(output), l.setOutput(output)) }

    private fun applySetPeqPreset(preset: PeqPreset) =
        operate { l -> settingDone(SettingRequest.SelectPeq(preset), l.setPeqPreset(preset)) }

    private fun volumeDone(outcome: VolumeOutcome) =
        view.copy(device = view.device?.copy(volumeDb = outcome.volumeDb), note = Note.Stepped(outcome))

    // The new state itself arrives as the DAC's echo, through onChanged.
    private fun settingDone(request: SettingRequest, outcome: SettingOutcome) =
        view.copy(note = Note.SettingApplied(request, outcome.sent))

    /**
     * Runs one write on the open link and shows what [attempt] makes of its
     * outcome. With no link nothing is sent. A refusal keeps the session; a
     * lost link ends it.
     */
    private fun operate(attempt: (DacLink) -> SessionView) {
        val l = link
        if (l == null) {
            show(view.copy(note = Note.StepFailed("not connected")))
            return
        }
        try {
            show(attempt(l))
        } catch (e: DeviceException.Refused) {
            show(view.copy(note = Note.StepRefused(e.reason)))
        } catch (e: DeviceException.NotConnected) {
            end(Note.Lost("not connected"))
        } catch (e: DeviceException.Disconnected) {
            end(Note.Lost(e.reason))
        } catch (e: Exception) {
            show(view.copy(note = Note.StepFailed(describe(e))))
        }
    }

    private fun ensure(askPermission: Boolean) {
        if (!visible || link != null) return
        val target = usb.find()
        if (target == null) {
            show(SessionView(Phase.NO_DEVICE))
            return
        }
        if (!usb.hasPermission(target)) {
            if (askPermission && askedPermissionFor != target) {
                askedPermissionFor = target
                usb.requestPermission(target)
            }
            show(view.copy(phase = Phase.NEEDS_PERMISSION, device = null))
            return
        }
        open(target)
    }

    /**
     * Opens and connects a link. Errors are caught as well as exceptions:
     * the first open loads the native library, and an UnsatisfiedLinkError
     * there must still end in a closed link and a shown reason, not a
     * screen stuck on Connecting.
     */
    private fun open(target: DacTarget) {
        val gen = ++generation
        show(SessionView(Phase.CONNECTING))
        val opened = try {
            links.open(target, eventsFor(gen))
        } catch (e: Throwable) {
            show(SessionView(Phase.DISCONNECTED, note = Note.ConnectFailed(describe(e))))
            return
        }
        link = opened
        linkTarget = target
        liveGeneration = gen
        val state = try {
            opened.connect()
        } catch (e: Throwable) {
            end(Note.ConnectFailed(describe(e)))
            return
        }
        show(SessionView(Phase.CONNECTED, device = state))
    }

    /** Closes the current link, if any, and shows why. */
    private fun end(note: Note) {
        val l = link
        link = null
        if (l != null) {
            endedTarget = linkTarget
            endedAt = scheduler.now()
            log("session ended: $note")
        }
        linkTarget = null
        liveGeneration = -1L
        idleClose?.cancel()
        idleClose = null
        l?.close()
        show(SessionView(idlePhase(), note = note))
    }

    /** The phase to show when no link is open. */
    private fun idlePhase(): Phase {
        val target = usb.find() ?: return Phase.NO_DEVICE
        return if (usb.hasPermission(target)) Phase.DISCONNECTED else Phase.NEEDS_PERMISSION
    }

    private fun eventsFor(gen: Long) = object : LinkEvents {
        override fun onChanged(state: DeviceState) = scheduler.execute {
            if (gen == liveGeneration) {
                // What the DAC reported, as it reported it, so a label on screen can be checked against it.
                if (state.sampleRate != view.device?.sampleRate) {
                    log("DAC reports sample rate ${state.sampleRate} (${state.sampleRateHz} Hz)")
                }
                show(view.copy(device = state))
            }
        }

        override fun onLost(reason: String) = scheduler.execute {
            if (gen == liveGeneration) end(Note.Lost(reason))
        }
    }

    private var noteCount = 0L

    /**
     * Publishes [next]. A note that isn't the one already shown gets the next
     * number; otherwise the shown number carries over, so [SessionView.noteSeq]
     * never decreases, whatever view [next] was built from (a reconnect starts
     * from a fresh one).
     */
    private fun show(next: SessionView) {
        val numbered = next.copy(noteSeq = if (next.note !== view.note) ++noteCount else view.noteSeq)
        view = numbered
        publish(numbered)
    }

    private fun describe(e: Throwable): String = e.message ?: e.javaClass.simpleName
}
