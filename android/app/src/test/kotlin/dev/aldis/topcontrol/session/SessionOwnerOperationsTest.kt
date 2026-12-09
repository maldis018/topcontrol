package dev.aldis.topcontrol.session

import dev.aldis.topcontrol.ffi.DeviceException
import dev.aldis.topcontrol.ffi.Input
import dev.aldis.topcontrol.ffi.Output
import dev.aldis.topcontrol.ffi.PeqPreset
import dev.aldis.topcontrol.ffi.VolumeLimit
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.VolumeOutcome
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.junit.runners.Parameterized

/** One write the screen can ask for: how to ask the owner, what the link should be asked, and what the note says. */
class Op(
    private val name: String,
    val call: (SessionOwner) -> Unit,
    val write: String,
    val request: SettingRequest?,
) {
    override fun toString() = name
}

/** What every write the screen can make has in common: nothing goes out without a session, and each failure is shown. */
@RunWith(Parameterized::class)
class SessionOwnerOperationsTest(private val op: Op) {
    companion object {
        @JvmStatic
        @Parameterized.Parameters(name = "{0}")
        fun operations() = listOf(
            Op("setVolumeDb", { it.setVolumeDb(-35.0) }, "volume -35.0", null),
            Op("setMuted", { it.setMuted(true) }, "muted true", SettingRequest.Mute(true)),
            Op("setPower", { it.setPower(false) }, "power false", SettingRequest.Power(false)),
            Op("setInput", { it.setInput(Input.Optical) }, "input Optical", SettingRequest.SelectInput(Input.Optical)),
            Op("setOutput", { it.setOutput(Output.Trs) }, "output Trs", SettingRequest.SelectOutput(Output.Trs)),
            Op("setPeqPreset", { it.setPeqPreset(PeqPreset.Eq2) }, "peq Eq2", SettingRequest.SelectPeq(PeqPreset.Eq2)),
        )
    }

    private val dac = "/dev/bus/usb/001/002"
    private lateinit var scheduler: FakeScheduler
    private lateinit var gate: FakeGate
    private lateinit var factory: FakeFactory
    private lateinit var owner: SessionOwner
    private var view = SessionView()

    @Before
    fun setUp() {
        scheduler = FakeScheduler()
        gate = FakeGate()
        factory = FakeFactory()
        owner = SessionOwner(gate, factory, scheduler, { VolumeLimits(-60.0, -20.0) }, { view = it })
    }

    private fun connected(): FakeLink {
        gate.attach(dac)
        owner.setVisible(true)
        scheduler.drain()
        assertEquals(Phase.CONNECTED, view.phase)
        return factory.opened.last()
    }

    private fun run() {
        op.call(owner)
        scheduler.drain()
    }

    /** The link is asked for exactly this write. */
    @Test
    fun goesToTheLink() {
        val link = connected()
        run()
        assertEquals(listOf(op.write), link.writes)
    }

    /** With no session the write isn't made, and the screen is told. */
    @Test
    fun withoutASessionNothingIsSent() {
        run()
        assertEquals(Note.StepFailed("not connected"), view.note)
        assertTrue(factory.opened.isEmpty())
    }

    /**
     * A link that has ended is never written to, even though it is still
     * the object the test holds. A setting write says "not connected"; a
     * volume write opens a new session on demand and goes to that one.
     */
    @Test
    fun afterTheSessionEndedNothingIsSent() {
        val link = connected()
        link.events.onLost("heartbeat failed")
        scheduler.drain()
        run()
        assertTrue(link.writes.isEmpty())
        if (op.request != null) {
            assertEquals(Note.StepFailed("not connected"), view.note)
        } else {
            assertEquals(listOf(op.write), factory.opened.last().writes)
        }
    }

    /** A refusal is shown and the session stays open. */
    @Test
    fun refusalIsShownAndKeepsTheSession() {
        val link = connected()
        link.writeFailure = DeviceException.Refused("the DAC is muted")
        run()
        assertEquals(Note.StepRefused("the DAC is muted"), view.note)
        assertEquals(Phase.CONNECTED, view.phase)
        assertEquals(0, link.closed)
    }

    /** A write that finds the session over ends it, with the reason. */
    @Test
    fun disconnectedEndsTheSession() {
        val link = connected()
        link.writeFailure = DeviceException.Disconnected("heartbeat failed")
        run()
        assertEquals(1, link.closed)
        assertEquals(Note.Lost("heartbeat failed"), view.note)
        assertEquals(Phase.DISCONNECTED, view.phase)
    }

    /** A write on a Device that isn't connected ends the session too. */
    @Test
    fun notConnectedEndsTheSession() {
        val link = connected()
        link.writeFailure = DeviceException.NotConnected()
        run()
        assertEquals(1, link.closed)
        assertEquals(Phase.DISCONNECTED, view.phase)
        assertEquals(Note.Lost("not connected"), view.note)
    }

    /** Any other failure is shown, and the session stays open for the next try. */
    @Test
    fun otherFailureIsShownAndKeepsTheSession() {
        val link = connected()
        link.writeFailure = DeviceException.Timeout("echo")
        run()
        assertTrue(view.note is Note.StepFailed)
        assertEquals(Phase.CONNECTED, view.phase)
        assertEquals(0, link.closed)
    }

    /** Each write that finishes shows an outcome, so the screen has something to say. */
    @Test
    fun successShowsAnOutcome() {
        connected()
        run()
        val note = view.note
        if (op.request == null) {
            assertTrue(note is Note.Stepped)
        } else {
            assertEquals(Note.SettingApplied(op.request, sent = true), note)
        }
    }
}

class SessionOwnerOperationDetailsTest {
    private val dac = "/dev/bus/usb/001/002"
    private lateinit var scheduler: FakeScheduler
    private lateinit var gate: FakeGate
    private lateinit var factory: FakeFactory
    private lateinit var owner: SessionOwner
    private var view = SessionView()
    private var limits = VolumeLimits(-60.0, -20.0)

    @Before
    fun setUp() {
        scheduler = FakeScheduler()
        gate = FakeGate()
        factory = FakeFactory()
        owner = SessionOwner(gate, factory, scheduler, { limits }, { view = it })
    }

    private fun connected(): FakeLink {
        gate.attach(dac)
        owner.setVisible(true)
        scheduler.drain()
        return factory.opened.last()
    }

    /** Going to a level hands the bridge the limits current at that moment. */
    @Test
    fun setVolumePassesTheCurrentLimits() {
        val link = connected()
        limits = VolumeLimits(-70.0, -35.0)
        owner.setVolumeDb(-40.0)
        scheduler.drain()
        assertEquals(listOf(VolumeLimits(-70.0, -35.0)), link.limitsSeen)
    }

    /** The shown volume and the limit note are the bridge's, not what was asked for. */
    @Test
    fun setVolumeShowsTheBridgesOutcome() {
        val link = connected()
        link.volumeResult = { VolumeOutcome(volumeDb = -20.0, sent = true, limited = VolumeLimit.CEILING) }
        owner.setVolumeDb(-5.0)
        scheduler.drain()
        assertEquals(-20.0, view.device!!.volumeDb, 0.0)
        assertEquals(VolumeLimit.CEILING, (view.note as Note.Stepped).outcome.limited)
    }

    /** Levels requested while one is waiting replace it: only the newest goes out, so a drag never queues writes. */
    @Test
    fun setVolumeSendsOnlyTheNewestTarget() {
        val link = connected()
        owner.setVolumeDb(-40.0)
        owner.setVolumeDb(-39.0)
        owner.setVolumeDb(-38.0)
        scheduler.drain()
        assertEquals(listOf("volume -38.0"), link.writes)
    }

    /** A level requested while the previous write runs goes out after it. */
    @Test
    fun setVolumeDuringAWriteFollowsIt() {
        val link = connected()
        link.volumeResult = { db ->
            if (link.writes.size == 1) owner.setVolumeDb(-36.0)
            VolumeOutcome(volumeDb = db, sent = true, limited = null)
        }
        owner.setVolumeDb(-40.0)
        scheduler.drain()
        assertEquals(listOf("volume -40.0", "volume -36.0"), link.writes)
    }

    /** A write the DAC already satisfied says it wasn't sent. */
    @Test
    fun settingAlreadyAppliedIsReportedAsNotSent() {
        val link = connected()
        link.settingSent = false
        owner.setMuted(true)
        scheduler.drain()
        assertEquals(Note.SettingApplied(SettingRequest.Mute(true), sent = false), view.note)
    }

    /** The same refusal twice is two notes: the screen has to show it again. */
    @Test
    fun anEqualNoteStillGetsANewSequenceNumber() {
        val link = connected()
        link.writeFailure = DeviceException.Refused("above the ceiling")
        owner.setMuted(false)
        scheduler.drain()
        val first = view.noteSeq
        owner.setMuted(false)
        scheduler.drain()
        assertNotEquals(first, view.noteSeq)
    }

    /**
     * The note count only goes up: a session that is lost, reconnected and
     * closed when idle starts each view from scratch, and a request the
     * screen made before still must not look unanswered afterwards.
     */
    @Test
    fun noteSeqNeverDecreases() {
        val seen = mutableListOf<Long>()
        owner = SessionOwner(gate, factory, scheduler, { limits }, { view = it; seen += it.noteSeq })
        val link = connected()
        link.writeFailure = DeviceException.Refused("above the ceiling")
        owner.setMuted(false)
        scheduler.drain()
        link.events.onLost("heartbeat failed")
        scheduler.drain()
        owner.connect()
        scheduler.drain()
        factory.opened.last().writeFailure = DeviceException.Refused("above the ceiling")
        owner.setMuted(false)
        scheduler.drain()
        owner.setVisible(false)
        scheduler.advance(SessionOwner.IDLE_CLOSE_MS + 1)
        owner.setVisible(true)
        scheduler.drain()
        assertEquals(Phase.CONNECTED, view.phase)
        assertEquals(seen.sorted(), seen)
        assertTrue(seen.last() >= 4)
    }

    /** A new reading from the DAC isn't a new note. */
    @Test
    fun aStateChangeKeepsTheNoteSequence() {
        val link = connected()
        link.writeFailure = DeviceException.Refused("above the ceiling")
        owner.setMuted(false)
        scheduler.drain()
        val seq = view.noteSeq
        link.events.onChanged(state(-31.0))
        scheduler.drain()
        assertEquals(-31.0, view.device!!.volumeDb, 0.0)
        assertEquals(seq, view.noteSeq)
    }
}
