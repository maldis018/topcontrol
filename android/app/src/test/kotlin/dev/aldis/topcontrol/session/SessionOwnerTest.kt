package dev.aldis.topcontrol.session

import dev.aldis.topcontrol.ffi.DeviceException
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.VolumeOutcome
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class SessionOwnerTest {
    private val dac = "/dev/bus/usb/001/002"
    private lateinit var scheduler: FakeScheduler
    private lateinit var gate: FakeGate
    private lateinit var factory: FakeFactory
    private lateinit var owner: SessionOwner
    private var view = SessionView()
    private var limits = VolumeLimits(-60.0, -20.0)
    private val logs = mutableListOf<String>()

    @Before
    fun setUp() {
        scheduler = FakeScheduler()
        gate = FakeGate()
        factory = FakeFactory()
        owner = SessionOwner(gate, factory, scheduler, { limits }, { view = it }, { logs += it })
    }

    /** Attaches the DAC with permission, shows the app, and returns the connected link. */
    private fun connected(name: String = dac): FakeLink {
        gate.attach(name)
        owner.setVisible(true)
        scheduler.drain()
        assertEquals(Phase.CONNECTED, view.phase)
        return factory.opened.last()
    }

    private fun detach(name: String = dac) {
        gate.detach()
        owner.onDetached(name)
        scheduler.drain()
    }

    /** Becoming visible with a permitted DAC opens a link and shows the state its connect read. */
    @Test
    fun visibleWithPermissionConnects() {
        factory.setUp = { it.connectResult = { state(-42.5) } }
        val link = connected()
        assertEquals(DacTarget(dac), link.target)
        assertEquals(-42.5, view.device!!.volumeDb, 0.0)
    }

    /** Showing the app twice doesn't open a second link over the first. */
    @Test
    fun secondVisibleStartKeepsTheLink() {
        connected()
        owner.setVisible(true)
        scheduler.drain()
        assertEquals(1, factory.opened.size)
    }

    /** The attach broadcast opens nothing while the app isn't visible: background sessions open only for a press. */
    @Test
    fun attachWhileHiddenDoesNotConnect() {
        gate.attach(dac)
        owner.onAttached()
        scheduler.drain()
        assertTrue(factory.opened.isEmpty())
    }

    /** A detach of our DAC closes the link and shows no device. */
    @Test
    fun detachEndsTheSession() {
        val link = connected()
        detach()
        assertEquals(1, link.closed)
        assertEquals(Phase.NO_DEVICE, view.phase)
        assertEquals(Note.Unplugged, view.note)
        assertNull(view.device)
    }

    /**
     * An unplug that first ends the link with a failed transfer, then
     * arrives as the detach broadcast, reads as an unplug, not as the
     * transfer error.
     */
    @Test
    fun detachAfterAFailedTransferSaysUnplugged() {
        val link = connected()
        link.events.onLost("interrupt OUT transfer failed")
        scheduler.drain()
        detach()
        assertEquals(Phase.NO_DEVICE, view.phase)
        assertEquals(Note.Unplugged, view.note)
    }

    /**
     * An unplug well after a failure (the user recovering from it) doesn't
     * replace the failure's reason with "unplugged".
     */
    @Test
    fun laterDetachKeepsTheFailureReason() {
        val link = connected()
        link.events.onLost("heartbeat failed")
        scheduler.drain()
        scheduler.advance(SessionOwner.UNPLUG_MATCH_MS + 1)
        detach()
        assertEquals(Phase.NO_DEVICE, view.phase)
        assertEquals(Note.Lost("heartbeat failed"), view.note)
    }

    /** A change of sample rate is logged as the DAC reported it, and a repeat isn't. */
    @Test
    fun sampleRateChangesAreLogged() {
        val link = connected()
        link.events.onChanged(state(-30.0).copy(sampleRate = "DSD1024", sampleRateHz = 45_158_400u))
        link.events.onChanged(state(-31.0).copy(sampleRate = "DSD1024", sampleRateHz = 45_158_400u))
        scheduler.drain()
        assertEquals(listOf("DAC reports sample rate DSD1024 (45158400 Hz)"), logs)
    }

    /** Every end is logged with its reason, so one the screen later replaces isn't lost. */
    @Test
    fun endLogsTheReason() {
        val link = connected()
        link.events.onLost("interrupt OUT transfer failed")
        scheduler.drain()
        assertTrue(logs.any { "interrupt OUT transfer failed" in it })
    }

    /** A detach of another device after our link failed keeps the failure's reason. */
    @Test
    fun otherDetachAfterAFailureKeepsTheReason() {
        val link = connected()
        link.events.onLost("heartbeat failed")
        scheduler.drain()
        owner.onDetached("/dev/bus/usb/001/009")
        scheduler.drain()
        assertEquals(Note.Lost("heartbeat failed"), view.note)
    }

    /** A detach of some other USB device leaves the session alone. */
    @Test
    fun detachOfAnotherDeviceIsIgnored() {
        val link = connected()
        owner.onDetached("/dev/bus/usb/001/009")
        scheduler.drain()
        assertEquals(0, link.closed)
        assertEquals(Phase.CONNECTED, view.phase)
    }

    /** After a detach, re-attaching opens a new link with a new Device. */
    @Test
    fun reattachReconnectsWithANewLink() {
        val first = connected()
        detach()
        gate.attach("/dev/bus/usb/001/003")
        owner.onAttached()
        scheduler.drain()
        assertEquals(2, factory.opened.size)
        val second = factory.opened.last()
        assertTrue(first !== second)
        assertEquals(Phase.CONNECTED, view.phase)
    }

    /**
     * The Disconnected event an old link sends after it was replaced (its
     * own shutdown, say) doesn't touch the new session.
     */
    @Test
    fun lostFromAnOldLinkIsIgnored() {
        val first = connected()
        detach()
        val second = connected("/dev/bus/usb/001/003")
        first.events.onLost("shutdown")
        scheduler.drain()
        assertEquals(0, second.closed)
        assertEquals(Phase.CONNECTED, view.phase)
    }

    /** A state change from an old link doesn't overwrite the new session's state. */
    @Test
    fun changeFromAnOldLinkIsIgnored() {
        val first = connected()
        detach()
        factory.setUp = { it.connectResult = { state(-50.0) } }
        connected("/dev/bus/usb/001/003")
        first.events.onChanged(state(-10.0))
        scheduler.drain()
        assertEquals(-50.0, view.device!!.volumeDb, 0.0)
    }

    /** A state change from the current link reaches the screen. */
    @Test
    fun changeFromTheCurrentLinkIsShown() {
        val link = connected()
        link.events.onChanged(state(-33.0))
        scheduler.drain()
        assertEquals(-33.0, view.device!!.volumeDb, 0.0)
    }

    /** The current link reporting itself lost (heartbeat or read failure) closes it, and a new start reconnects. */
    @Test
    fun lostFromTheCurrentLinkEndsTheSession() {
        val link = connected()
        link.events.onLost("heartbeat failed")
        scheduler.drain()
        assertEquals(1, link.closed)
        assertEquals(Phase.DISCONNECTED, view.phase)
        assertEquals(Note.Lost("heartbeat failed"), view.note)
        owner.connect()
        scheduler.drain()
        assertEquals(2, factory.opened.size)
        assertEquals(Phase.CONNECTED, view.phase)
    }

    /** A failed connect closes the half-open link (interface claimed, reader running). */
    @Test
    fun failedConnectClosesTheLink() {
        factory.setUp = { it.connectResult = { throw DeviceException.Timeout("handshake") } }
        gate.attach(dac)
        owner.setVisible(true)
        scheduler.drain()
        val link = factory.opened.single()
        assertEquals(1, link.closed)
        assertEquals(Phase.DISCONNECTED, view.phase)
        assertTrue(view.note is Note.ConnectFailed)
    }

    /** A link that can't even open leaves no link and says why. */
    @Test
    fun failedOpenShowsTheReason() {
        factory.failOpen = java.io.IOException("claimInterface failed")
        gate.attach(dac)
        owner.setVisible(true)
        scheduler.drain()
        assertEquals(Phase.DISCONNECTED, view.phase)
        assertEquals(Note.ConnectFailed("claimInterface failed"), view.note)
    }

    /** An Error from opening (the native library failing to load) still ends in a shown reason, not Connecting. */
    @Test
    fun errorWhileOpeningIsShown() {
        factory.failOpen = UnsatisfiedLinkError("libtopctl_android.so not found")
        gate.attach(dac)
        owner.setVisible(true)
        scheduler.drain()
        assertEquals(Phase.DISCONNECTED, view.phase)
        assertEquals(Note.ConnectFailed("libtopctl_android.so not found"), view.note)
    }

    /** An Error from connect closes the link like any other connect failure. */
    @Test
    fun errorWhileConnectingClosesTheLink() {
        factory.setUp = { it.connectResult = { throw ExceptionInInitializerError("uniffi init") } }
        gate.attach(dac)
        owner.setVisible(true)
        scheduler.drain()
        assertEquals(1, factory.opened.single().closed)
        assertEquals(Phase.DISCONNECTED, view.phase)
    }

    /** Once hidden, the session closes after IDLE_CLOSE_MS, not before. */
    @Test
    fun hiddenClosesAfterTheIdleTime() {
        val link = connected()
        owner.setVisible(false)
        scheduler.advance(SessionOwner.IDLE_CLOSE_MS - 1)
        assertEquals(0, link.closed)
        scheduler.advance(1)
        assertEquals(1, link.closed)
        assertEquals(Note.ClosedWhenIdle, view.note)
    }

    /** Coming back before the idle time cancels that close; hiding again starts a fresh wait. */
    @Test
    fun visibleAgainCancelsTheIdleClose() {
        val link = connected()
        owner.setVisible(false)
        scheduler.advance(1_000)
        owner.setVisible(true)
        scheduler.advance(1_000)
        owner.setVisible(false)
        scheduler.advance(SessionOwner.IDLE_CLOSE_MS - 1)
        assertEquals(0, link.closed)
        scheduler.advance(1)
        assertEquals(1, link.closed)
    }

    /** A detach while hidden keeps its own note when the idle time later passes. */
    @Test
    fun detachWhileHiddenCancelsTheIdleClose() {
        connected()
        owner.setVisible(false)
        scheduler.advance(1_000)
        detach()
        scheduler.advance(SessionOwner.IDLE_CLOSE_MS)
        assertEquals(Note.Unplugged, view.note)
    }

    /** Hiding the app with no session open schedules no idle close. */
    @Test
    fun hiddenWithoutASessionSchedulesNothing() {
        gate.attach(dac, permit = false)
        owner.setVisible(true)
        scheduler.drain()
        owner.setVisible(false)
        scheduler.advance(SessionOwner.IDLE_CLOSE_MS)
        assertEquals(Phase.NEEDS_PERMISSION, view.phase)
        assertNull(view.note)
    }

    /** After a denial, coming back to the app doesn't ask again on its own (Connect does). */
    @Test
    fun deniedPermissionIsNotAskedAgainOnStart() {
        gate.attach(dac, permit = false)
        owner.setVisible(true)
        scheduler.drain()
        owner.onPermissionResult()
        owner.setVisible(false)
        owner.setVisible(true)
        scheduler.drain()
        assertEquals(1, gate.requests.size)
    }

    /** Without permission the app asks once per attach, not on every start. */
    @Test
    fun permissionIsAskedOncePerAttach() {
        gate.attach(dac, permit = false)
        owner.setVisible(true)
        scheduler.drain()
        assertEquals(Phase.NEEDS_PERMISSION, view.phase)
        owner.setVisible(false)
        owner.setVisible(true)
        scheduler.drain()
        assertEquals(listOf(DacTarget(dac)), gate.requests)
    }

    /** The Connect button (or an attach intent) asks again after a denial. */
    @Test
    fun connectAsksForPermissionAgain() {
        gate.attach(dac, permit = false)
        owner.setVisible(true)
        scheduler.drain()
        owner.connect()
        scheduler.drain()
        assertEquals(2, gate.requests.size)
    }

    /** The attach broadcast never asks: the system's own attach dialog is already up. */
    @Test
    fun attachBroadcastDoesNotAskForPermission() {
        owner.setVisible(true)
        scheduler.drain()
        gate.attach(dac, permit = false)
        owner.onAttached()
        scheduler.drain()
        assertTrue(gate.requests.isEmpty())
        assertEquals(Phase.NEEDS_PERMISSION, view.phase)
    }

    /** A granted permission opens the session. */
    @Test
    fun grantedPermissionConnects() {
        val t = gate.attach(dac, permit = false)
        owner.setVisible(true)
        scheduler.drain()
        gate.permitted += t
        owner.onPermissionResult()
        scheduler.drain()
        assertEquals(Phase.CONNECTED, view.phase)
    }

    /**
     * The permission answer is checked again with UsbManager, so a
     * broadcast that claims a grant (spoofed, or a denial) opens nothing.
     */
    @Test
    fun permissionResultIsCheckedNotTrusted() {
        gate.attach(dac, permit = false)
        owner.setVisible(true)
        scheduler.drain()
        owner.onPermissionResult()
        scheduler.drain()
        assertTrue(factory.opened.isEmpty())
        assertEquals(Phase.NEEDS_PERMISSION, view.phase)
        assertEquals(Note.PermissionDenied, view.note)
    }

    /** A grant that arrives after the app was hidden doesn't open a session in the background. */
    @Test
    fun permissionResultWhileHiddenDoesNotConnect() {
        val t = gate.attach(dac, permit = false)
        owner.setVisible(true)
        scheduler.drain()
        owner.setVisible(false)
        gate.permitted += t
        owner.onPermissionResult()
        scheduler.drain()
        assertTrue(factory.opened.isEmpty())
    }

    /** Unplugging a DAC that was waiting for permission shows no device. */
    @Test
    fun detachWithoutALinkUpdatesThePhase() {
        gate.attach(dac, permit = false)
        owner.setVisible(true)
        scheduler.drain()
        detach()
        assertEquals(Phase.NO_DEVICE, view.phase)
    }

    /** A step updates the shown volume from the outcome. */
    @Test
    fun stepShowsTheConfirmedVolume() {
        val link = connected()
        owner.volumeStep(-1)
        scheduler.drain()
        assertEquals(listOf(-1), link.steps)
        assertEquals(-30.5, view.device!!.volumeDb, 0.0)
        assertTrue(view.note is Note.Stepped)
    }

    /** Each step hands Rust the limits current at that step, read from the supplier every time. */
    @Test
    fun stepPassesTheCurrentLimits() {
        val link = connected()
        owner.volumeStep(+1)
        scheduler.drain()
        limits = VolumeLimits(-70.0, -35.0)
        owner.volumeStep(+1)
        scheduler.drain()
        assertEquals(listOf(VolumeLimits(-60.0, -20.0), VolumeLimits(-70.0, -35.0)), link.limitsSeen)
    }

    /** A step with no DAC attached sends nothing and says so. */
    @Test
    fun stepWhileDisconnectedIsRefused() {
        owner.volumeStep(+1)
        scheduler.drain()
        assertEquals(Note.StepFailed("not connected"), view.note)
    }

    /** Presses made while a step is queued add up and go out as one write. */
    @Test
    fun queuedPressesAreSentAsOneWrite() {
        val link = connected()
        owner.volumeStep(+1)
        owner.volumeStep(+1)
        scheduler.drain()
        assertEquals(listOf(2), link.steps)
    }

    /** However many presses queue up, they add up to at most MAX_PENDING_STEPS either way. */
    @Test
    fun queuedPressesAreCapped() {
        val link = connected()
        repeat(SessionOwner.MAX_PENDING_STEPS + 3) { owner.volumeStep(+1) }
        scheduler.drain()
        repeat(SessionOwner.MAX_PENDING_STEPS + 3) { owner.volumeStep(-1) }
        scheduler.drain()
        assertEquals(listOf(SessionOwner.MAX_PENDING_STEPS, -SessionOwner.MAX_PENDING_STEPS), link.steps)
    }

    /** Presses that cancel out send nothing. */
    @Test
    fun pressesThatCancelOutSendNothing() {
        val link = connected()
        owner.volumeStep(+1)
        owner.volumeStep(-1)
        scheduler.drain()
        assertTrue(link.steps.isEmpty())
    }

    /** Presses made while a write is running go out as the next write, after it. */
    @Test
    fun pressesDuringAWriteFollowIt() {
        val link = connected()
        link.stepResult = { steps ->
            if (link.steps.size == 1) {
                owner.volumeStep(-1)
                owner.volumeStep(-1)
            }
            VolumeOutcome(-30.0 + steps * 0.5, sent = true, limited = null)
        }
        owner.volumeStep(-1)
        scheduler.drain()
        assertEquals(listOf(-1, -2), link.steps)
    }

    /** A press with no session open opens one, even while the app is hidden, and then applies the press. */
    @Test
    fun pressWhileClosedOpensAndApplies() {
        gate.attach(dac)
        owner.volumeStep(-1)
        scheduler.drain()
        val link = factory.opened.single()
        assertEquals(listOf(-1), link.steps)
        assertEquals(Phase.CONNECTED, view.phase)
        assertEquals(-30.5, view.device!!.volumeDb, 0.0)
    }

    /** Presses made while the on-demand open runs are applied after the first one, as one write. */
    @Test
    fun pressesDuringTheOpenFollowAsOneWrite() {
        gate.attach(dac)
        factory.whileOpening = { repeat(5) { owner.volumeStep(-1) } }
        owner.volumeStep(-1)
        scheduler.drain()
        assertEquals(listOf(-1, -SessionOwner.MAX_PENDING_STEPS), factory.opened.single().steps)
    }

    /** A press in the background never asks for USB permission: it sends nothing and says why. */
    @Test
    fun pressWithoutPermissionDoesNotAsk() {
        gate.attach(dac, permit = false)
        owner.volumeStep(+1)
        scheduler.drain()
        assertTrue(gate.requests.isEmpty())
        assertTrue(factory.opened.isEmpty())
        assertEquals(Phase.NEEDS_PERMISSION, view.phase)
        assertEquals(Note.StepFailed("no USB permission"), view.note)
    }

    /** Presses made during an open that fails are dropped, not replayed by another open. */
    @Test
    fun failedOpenDropsTheQueuedPresses() {
        gate.attach(dac)
        var attempts = 0
        factory.whileOpening = { if (attempts++ == 0) owner.volumeStep(-1) }
        factory.failOpen = java.io.IOException("claimInterface failed")
        owner.volumeStep(-1)
        scheduler.drain()
        assertEquals(1, attempts)
        assertEquals(Note.ConnectFailed("claimInterface failed"), view.note)
    }

    /** A session opened by a press while hidden closes IDLE_CLOSE_MS after the last press. */
    @Test
    fun idleCloseCountsFromTheLastPress() {
        gate.attach(dac)
        owner.volumeStep(-1)
        scheduler.drain()
        val link = factory.opened.single()
        scheduler.advance(20_000)
        owner.volumeStep(-1)
        scheduler.advance(SessionOwner.IDLE_CLOSE_MS - 1)
        assertEquals(0, link.closed)
        scheduler.advance(1)
        assertEquals(1, link.closed)
        assertEquals(Note.ClosedWhenIdle, view.note)
    }

    /** A press soon after the app went to the background moves the idle close to IDLE_CLOSE_MS after the press. */
    @Test
    fun pressAfterHidingPushesTheIdleCloseBack() {
        val link = connected()
        owner.setVisible(false)
        scheduler.advance(10_000)
        owner.volumeStep(+1)
        scheduler.advance(SessionOwner.IDLE_CLOSE_MS - 1)
        assertEquals(0, link.closed)
        scheduler.advance(1)
        assertEquals(1, link.closed)
    }

    /** While the app is visible, presses never start an idle close. */
    @Test
    fun pressWhileVisibleKeepsTheSessionOpen() {
        val link = connected()
        owner.volumeStep(+1)
        scheduler.advance(SessionOwner.IDLE_CLOSE_MS * 2)
        assertEquals(0, link.closed)
    }

    /** Showing the app cancels an idle close that a background press started. */
    @Test
    fun visibleCancelsAPressIdleClose() {
        gate.attach(dac)
        owner.volumeStep(-1)
        scheduler.drain()
        owner.setVisible(true)
        scheduler.advance(SessionOwner.IDLE_CLOSE_MS * 2)
        assertEquals(0, factory.opened.single().closed)
        assertEquals(1, factory.opened.size)
    }

    /** After an idle close, the next press opens a new session and applies the press. */
    @Test
    fun pressAfterAnIdleCloseReopens() {
        val first = connected()
        owner.setVisible(false)
        scheduler.advance(SessionOwner.IDLE_CLOSE_MS)
        assertEquals(1, first.closed)
        owner.volumeStep(+1)
        scheduler.drain()
        assertEquals(2, factory.opened.size)
        assertEquals(listOf(1), factory.opened.last().steps)
        assertTrue(first.steps.isEmpty())
    }

    /** A press after the DAC was unplugged opens nothing. */
    @Test
    fun pressAfterADetachOpensNothing() {
        gate.attach(dac)
        owner.volumeStep(-1)
        scheduler.drain()
        detach()
        owner.volumeStep(-1)
        scheduler.drain()
        assertEquals(1, factory.opened.size)
        assertEquals(Phase.NO_DEVICE, view.phase)
        assertEquals(Note.StepFailed("not connected"), view.note)
    }

    /** The hold's lowering opens a session on demand and reports the volume before and the confirmed result. */
    @Test
    fun lowerOpensOnDemandAndReportsBeforeAndAfter() {
        gate.attach(dac)
        factory.setUp = { it.connectResult = { state(-40.0) } }
        var result: SessionOwner.Lowered? = null
        owner.lowerVolumeBy(6.0) { result = it }
        scheduler.drain()
        assertEquals(listOf(6.0), factory.opened.single().lowered)
        assertEquals(-40.0, result!!.beforeDb, 0.0)
        assertEquals(-36.0, result!!.outcome.volumeDb, 0.0)
    }

    /** The hold's lowering counts as activity: while hidden, it restarts the idle close. */
    @Test
    fun lowerRestartsTheIdleClose() {
        val link = connected()
        owner.setVisible(false)
        scheduler.advance(20_000)
        owner.lowerVolumeBy(6.0) {}
        scheduler.advance(SessionOwner.IDLE_CLOSE_MS - 1)
        assertEquals(0, link.closed)
        scheduler.advance(1)
        assertEquals(1, link.closed)
    }

    /** The lowered volume reaches the view, so the bar follows it. */
    @Test
    fun lowerShowsTheNewVolume() {
        connected()
        owner.lowerVolumeBy(6.0) {}
        scheduler.drain()
        assertEquals(-36.0, view.device!!.volumeDb, 0.0)
    }

    /** A refused lowering reports null, so the hold doesn't raise media volume. */
    @Test
    fun refusedLowerReportsNothingLowered() {
        val link = connected()
        link.lowerResult = { throw DeviceException.Refused("the DAC can't go 30.0 dB below -80.0 dB") }
        var called = false
        var result: SessionOwner.Lowered? = SessionOwner.Lowered(0.0, VolumeOutcome(0.0, true, null))
        owner.lowerVolumeBy(30.0) {
            called = true
            result = it
        }
        scheduler.drain()
        assertTrue(called)
        assertNull(result)
        assertEquals(0, link.closed)
    }

    /** A lowering with no DAC attached reports null and opens nothing. */
    @Test
    fun lowerWithoutADacReportsNothingLowered() {
        var called = false
        owner.lowerVolumeBy(6.0) { called = it == null }
        scheduler.drain()
        assertTrue(called)
        assertTrue(factory.opened.isEmpty())
    }

    /** The hold's restore goes through the bridge and reports where the write confirmed the DAC, not the target. */
    @Test
    fun restoreReportsTheConfirmedVolume() {
        val link = connected()
        link.volumeResult = { VolumeOutcome(volumeDb = -36.0, sent = true, limited = null) }
        var result: VolumeOutcome? = null
        owner.restoreVolumeDb(-30.0) { result = it }
        scheduler.drain()
        assertEquals(listOf("volume -30.0"), link.writes)
        assertEquals(-36.0, result!!.volumeDb, 0.0)
        assertEquals(-36.0, view.device!!.volumeDb, 0.0)
    }

    /** A restore the bridge refuses reports null, so the hold doesn't take the target as reached. */
    @Test
    fun refusedRestoreReportsNothing() {
        val link = connected()
        link.writeFailure = DeviceException.Refused("above the ceiling")
        var called = false
        var result: VolumeOutcome? = VolumeOutcome(0.0, true, null)
        owner.restoreVolumeDb(-30.0) {
            called = true
            result = it
        }
        scheduler.drain()
        assertTrue(called)
        assertNull(result)
    }

    /** A refusal from Rust is shown and the session stays open. */
    @Test
    fun refusedStepKeepsTheSession() {
        val link = connected()
        link.stepResult = { throw DeviceException.Refused("above the ceiling") }
        owner.volumeStep(+1)
        scheduler.drain()
        assertEquals(Note.StepRefused("above the ceiling"), view.note)
        assertEquals(0, link.closed)
        assertEquals(Phase.CONNECTED, view.phase)
    }

    /** A step that finds the session disconnected ends it. */
    @Test
    fun disconnectedStepEndsTheSession() {
        val link = connected()
        link.stepResult = { throw DeviceException.Disconnected("heartbeat failed") }
        owner.volumeStep(+1)
        scheduler.drain()
        assertEquals(1, link.closed)
        assertEquals(Note.Lost("heartbeat failed"), view.note)
    }

    /** A step that finds the Device not connected ends the session too. */
    @Test
    fun notConnectedStepEndsTheSession() {
        val link = connected()
        link.stepResult = { throw DeviceException.NotConnected() }
        owner.volumeStep(-1)
        scheduler.drain()
        assertEquals(1, link.closed)
        assertEquals(Phase.DISCONNECTED, view.phase)
    }

    /** Any other step failure is shown, and the next press still goes through. */
    @Test
    fun failedStepIsShown() {
        val link = connected()
        link.stepResult = { throw DeviceException.Timeout("volume echo") }
        owner.volumeStep(-1)
        scheduler.drain()
        assertTrue(view.note is Note.StepFailed)
        owner.volumeStep(-1)
        scheduler.drain()
        assertEquals(2, link.steps.size)
    }
}
