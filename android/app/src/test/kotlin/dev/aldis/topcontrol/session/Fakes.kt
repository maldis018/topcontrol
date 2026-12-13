package dev.aldis.topcontrol.session

import dev.aldis.topcontrol.ffi.BluetoothMode
import dev.aldis.topcontrol.ffi.DecodeMode
import dev.aldis.topcontrol.ffi.DeviceState
import dev.aldis.topcontrol.ffi.Input
import dev.aldis.topcontrol.ffi.OptionMasks
import dev.aldis.topcontrol.ffi.Output
import dev.aldis.topcontrol.ffi.OutputLevel
import dev.aldis.topcontrol.ffi.PeqPreset
import dev.aldis.topcontrol.ffi.Polarity
import dev.aldis.topcontrol.ffi.SettingOutcome
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.VolumeOutcome

/** A DeviceState as the DAC would report it; only the volume varies in these tests. */
fun state(volumeDb: Double) = DeviceState(
    volumeDb = volumeDb,
    muted = false,
    powered = true,
    firmware = "1.69",
    deviceName = "E50 II",
    input = Input.Usb,
    output = Output.Rca,
    peqPreset = PeqPreset.Off,
    decodeMode = DecodeMode.Preamp,
    outputLevel = OutputLevel.Low,
    polarity = Polarity.Normal,
    pcmFilter = 0,
    dsdFilter = 0,
    brightness = 0,
    balanceTenthsDb = 0,
    autoPowerTimeoutMinutes = 0,
    dimScreenTimeoutSeconds = 0,
    sampleRate = "none",
    sampleRateHz = null,
    bluetoothMode = BluetoothMode.Off,
    bluetoothConnected = false,
    aptxAdaptive = false,
    bluetoothFirmware = "",
    usbFirmware = "1.69/1.69",
    masks = OptionMasks(0u, 0u, 0u, 0u, 0u, 0u),
)

/** A single-threaded scheduler driven by hand, with a fake clock. */
class FakeScheduler : Scheduler {
    private class Timed(val at: Long, val task: () -> Unit, var canceled: Boolean = false)

    private val queue = ArrayDeque<() -> Unit>()
    private val timed = mutableListOf<Timed>()
    private var clock = 0L

    override fun now() = clock

    override fun execute(task: () -> Unit) {
        queue.addLast(task)
    }

    override fun schedule(delayMs: Long, task: () -> Unit): Cancelable {
        val t = Timed(clock + delayMs, task)
        timed += t
        return Cancelable { t.canceled = true }
    }

    /** Runs queued tasks (and what they queue) until none are left. */
    fun drain() {
        while (queue.isNotEmpty()) queue.removeFirst()()
    }

    /** Moves the clock forward, running each timer that comes due, in order. */
    fun advance(ms: Long) {
        val end = clock + ms
        drain()
        while (true) {
            val next = timed.filter { !it.canceled && it.at <= end }.minByOrNull { it.at } ?: break
            timed.remove(next)
            clock = next.at
            next.task()
            drain()
        }
        clock = end
    }
}

/** A USB bus with at most one DAC on it. */
class FakeGate : UsbGate {
    var attached: DacTarget? = null
    val permitted = mutableSetOf<DacTarget>()
    val requests = mutableListOf<DacTarget>()

    override fun find(): DacTarget? = attached

    override fun hasPermission(target: DacTarget) = target in permitted

    override fun requestPermission(target: DacTarget) {
        requests += target
    }

    /** Attaches a DAC at [name], with permission already held when [permit]. */
    fun attach(name: String, permit: Boolean = true): DacTarget {
        val t = DacTarget(name)
        attached = t
        if (permit) permitted += t
        return t
    }

    fun detach() {
        permitted.clear()
        attached = null
    }
}

/** A link whose answers each test sets up. */
class FakeLink(val target: DacTarget, val events: LinkEvents) : DacLink {
    var connectResult: () -> DeviceState = { state(-30.0) }
    var stepResult: (Int) -> VolumeOutcome = { steps -> VolumeOutcome(volumeDb = -30.0 + steps * 0.5, sent = true, limited = null) }
    var lowerResult: (Double) -> VolumeOutcome = { db -> VolumeOutcome(volumeDb = -30.0 - db, sent = true, limited = null) }
    val steps = mutableListOf<Int>()
    val lowered = mutableListOf<Double>()
    val limitsSeen = mutableListOf<VolumeLimits>()

    /** Every write after a step, as the bridge was asked for it: "volume -30.0", "muted true", "input Usb". */
    val writes = mutableListOf<String>()

    /** Thrown by every write after it is recorded in [writes], as the bridge does when it refuses or fails. */
    var writeFailure: Throwable? = null
    var settingSent = true
    var volumeResult: (Double) -> VolumeOutcome = { db -> VolumeOutcome(volumeDb = db, sent = true, limited = null) }
    var closed = 0
        private set

    override fun connect(): DeviceState = connectResult()

    override fun volumeStep(steps: Int, limits: VolumeLimits): VolumeOutcome {
        this.steps += steps
        limitsSeen += limits
        return stepResult(steps)
    }

    override fun setVolumeDb(db: Double, limits: VolumeLimits): VolumeOutcome {
        limitsSeen += limits
        return write("volume $db") { volumeResult(db) }
    }

    override fun setMuted(muted: Boolean) = setting("muted $muted")

    override fun setPower(on: Boolean) = setting("power $on")

    override fun setInput(input: Input) = setting("input ${input::class.simpleName}")

    override fun setOutput(output: Output) = setting("output ${output::class.simpleName}")

    override fun setPeqPreset(preset: PeqPreset) = setting("peq ${preset::class.simpleName}")

    private fun setting(what: String) = write(what) { SettingOutcome(sent = settingSent) }

    private fun <T> write(what: String, result: () -> T): T {
        writes += what
        writeFailure?.let { throw it }
        return result()
    }

    override fun lowerVolumeBy(db: Double): VolumeOutcome {
        lowered += db
        return lowerResult(db)
    }

    override fun close() {
        closed++
    }
}

/** Opens [FakeLink]s; [setUp] runs on each before the owner sees it. */
class FakeFactory : LinkFactory {
    val opened = mutableListOf<FakeLink>()
    var failOpen: Throwable? = null
    var setUp: (FakeLink) -> Unit = {}

    /** Runs as each open starts, before it can fail: what happens "during" the open. */
    var whileOpening: () -> Unit = {}

    override fun open(target: DacTarget, events: LinkEvents): DacLink {
        whileOpening()
        failOpen?.let { throw it }
        return FakeLink(target, events).also {
            setUp(it)
            opened += it
        }
    }
}
