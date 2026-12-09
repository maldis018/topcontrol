package dev.aldis.topcontrol.keys

import android.os.Handler
import android.os.SystemClock
import dev.aldis.topcontrol.session.Cancelable
import dev.aldis.topcontrol.session.Scheduler

/** The main thread, as a [Scheduler] for the keys' logic. */
class MainScheduler(private val main: Handler) : Scheduler {
    override fun execute(task: () -> Unit) {
        main.post(task)
    }

    override fun schedule(delayMs: Long, task: () -> Unit): Cancelable {
        val r = Runnable(task)
        main.postDelayed(r, delayMs)
        return Cancelable { main.removeCallbacks(r) }
    }

    override fun now(): Long = SystemClock.elapsedRealtime()
}
