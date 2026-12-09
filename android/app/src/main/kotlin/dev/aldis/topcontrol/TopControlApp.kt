package dev.aldis.topcontrol

import android.app.Application
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import androidx.datastore.core.DataStore
import androidx.datastore.core.handlers.ReplaceFileCorruptionHandler
import androidx.datastore.preferences.core.PreferenceDataStoreFactory
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.emptyPreferences
import dev.aldis.topcontrol.session.Cancelable
import dev.aldis.topcontrol.session.Scheduler
import dev.aldis.topcontrol.session.SessionOwner
import dev.aldis.topcontrol.session.SessionView
import dev.aldis.topcontrol.settings.LimitsStore
import dev.aldis.topcontrol.usb.AndroidUsbGate
import dev.aldis.topcontrol.usb.UsbDacLink
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

/** Holds the one [SessionOwner], so the session outlives any activity. */
class TopControlApp : Application() {
    lateinit var session: SessionOwner
        private set

    /** The volume floor and ceiling the user chose. */
    lateinit var limitsStore: LimitsStore
        private set

    private val latest = MutableStateFlow(SessionView())

    /** The session's latest view, updated on the main thread. */
    val views: StateFlow<SessionView> = latest.asStateFlow()

    override fun onCreate() {
        super.onCreate()
        val main = Handler(Looper.getMainLooper())
        limitsStore = LimitsStore.open(limitsDataStore(), log = { Log.w("LimitsStore", it) })
        val gate = AndroidUsbGate(this)
        session = SessionOwner(
            usb = gate,
            links = UsbDacLink.Factory(gate.manager),
            scheduler = SessionThread(),
            limits = { limitsStore.limits.value },
            log = { Log.i("SessionOwner", it) },
            publish = { next -> main.post { latest.value = next } },
        )
        gate.register(session)
    }

    private fun limitsDataStore(): DataStore<Preferences> = PreferenceDataStoreFactory.create(
        corruptionHandler = ReplaceFileCorruptionHandler { emptyPreferences() },
        scope = CoroutineScope(SupervisorJob() + Dispatchers.IO),
        produceFile = { filesDir.resolve("datastore/limits.preferences_pb") },
    )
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
