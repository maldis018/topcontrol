package dev.aldis.topcontrol

import android.app.Application
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import dev.aldis.topcontrol.ffi.defaultLimits
import dev.aldis.topcontrol.session.Cancelable
import dev.aldis.topcontrol.session.Scheduler
import dev.aldis.topcontrol.session.SessionOwner
import dev.aldis.topcontrol.session.SessionView
import dev.aldis.topcontrol.usb.AndroidUsbGate
import dev.aldis.topcontrol.usb.UsbDacLink
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

/** Holds the one [SessionOwner], so the session outlives any activity. */
class TopControlApp : Application() {
    lateinit var session: SessionOwner
        private set

    /** The latest view, and who to tell about the next one. Main thread only. */
    var view = SessionView()
        private set
    var onView: ((SessionView) -> Unit)? = null

    override fun onCreate() {
        super.onCreate()
        val main = Handler(Looper.getMainLooper())
        val gate = AndroidUsbGate(this)
        session = SessionOwner(
            usb = gate,
            links = UsbDacLink.Factory(gate.manager),
            scheduler = SessionThread(),
            limits = ::defaultLimits,
            log = { Log.i("SessionOwner", it) },
            publish = { next ->
                main.post {
                    view = next
                    onView?.invoke(next)
                }
            },
        )
        gate.register(session)
    }
}

/** The session thread. A task that throws is logged, and the thread carries on. */
private class SessionThread : Scheduler {
    private val executor = Executors.newSingleThreadScheduledExecutor { r -> Thread(r, "topcontrol-session") }

    override fun execute(task: () -> Unit) {
        executor.execute(guarded(task))
    }

    override fun schedule(delayMs: Long, task: () -> Unit): Cancelable {
        val future = executor.schedule(guarded(task), delayMs, TimeUnit.MILLISECONDS)
        return Cancelable { future.cancel(false) }
    }

    override fun now(): Long = SystemClock.elapsedRealtime()

    private fun guarded(task: () -> Unit) = Runnable {
        try {
            task()
        } catch (e: Throwable) {
            // Logged rather than left in the executor's future, where
            // nothing would ever look at it.
            Log.e("SessionThread", "session task failed", e)
        }
    }
}
