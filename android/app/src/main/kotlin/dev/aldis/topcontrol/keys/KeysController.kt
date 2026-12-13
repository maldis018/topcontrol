package dev.aldis.topcontrol.keys

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.hardware.usb.UsbManager
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.AudioPlaybackConfiguration
import android.media.MediaRouter
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.KeyEvent
import android.view.ViewTreeObserver
import android.widget.Toast
import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.TopControlApp
import dev.aldis.topcontrol.ffi.VolumeOutcome
import dev.aldis.topcontrol.session.SessionOwner
import dev.aldis.topcontrol.usb.E50
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/**
 * The volume keys, app-wide: owns the bar's state ([RemoteVolume]), the key
 * routing ([VolumeKeys]), the media-volume hold and the switch for
 * [KeyService]. Everything runs on the main thread; DAC writes go through
 * the app's SessionOwner, never anywhere else.
 *
 * It follows the app's visibility (and its window's focus, for the hold)
 * through ActivityLifecycleCallbacks, so the activity only has to forward
 * its key events ([onKeyEvent]).
 *
 * Where media plays is re-checked on every audio change it hears of:
 * output devices added or removed, the system audio route changing
 * (MediaRouter), any app's playback changing, media volume changing, and
 * the DAC's phase. A key press checks again before it goes to the DAC.
 */
class KeysController(private val app: TopControlApp) : Application.ActivityLifecycleCallbacks {
    companion object {
        private const val TAG = "Keys"
        private const val PREFS = "keys"
        private const val ASKED_NOTIFICATIONS = "asked_notifications"
        private const val NOTIFICATIONS_REQUEST = 1

        // Not in the public SDK as a constant, but sent by AudioService on
        // every stream volume change.
        private const val VOLUME_CHANGED = "android.media.VOLUME_CHANGED_ACTION"
    }

    private val main = Handler(Looper.getMainLooper())
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val audio = app.getSystemService(AudioManager::class.java)
    private val usb = app.getSystemService(UsbManager::class.java)
    private val slot = BarSlot()
    private val remote = RemoteVolume(slot)
    private val holdStatus = MutableStateFlow(HoldStatus.OFF_ROUTE)
    private val backgroundOn = MutableStateFlow(false)
    private var shownActivity: Activity? = null
    private val routeOnDac = MutableStateFlow(false)
    private val keysRoute = KeysRoute(MainScheduler(main), { media.routeSample() }) { routeOnDac.value = it }
    private val media = AndroidMediaVolume(audio, ::dacReady, ::appFocused)
    private val focus = ViewTreeObserver.OnWindowFocusChangeListener { has -> if (has) hold.onFocusGained() }

    private val writes = object : VolumeWrites {
        override fun volumeStep(steps: Int) = app.session.volumeStep(steps)

        override fun setVolumeDb(db: Double) = app.session.setVolumeDb(db)
    }

    /** Whether the volume keys go to the DAC: the keys service's session is active only then. */
    val keysOnDac: StateFlow<Boolean> = routeOnDac.asStateFlow()

    /** Where the media-volume hold stands, for the notice and the help text. */
    val mediaVolume: StateFlow<HoldStatus> = holdStatus.asStateFlow()

    /** Whether the keys service is running, so the keys work in the background. */
    val backgroundKeys: StateFlow<Boolean> = backgroundOn.asStateFlow()

    private val dacVolume = object : DacVolume {
        override fun lowerBy(db: Double, done: (SessionOwner.Lowered?) -> Unit) = app.session.lowerVolumeBy(db, done)

        override fun setTo(db: Double, done: (VolumeOutcome?) -> Unit) = app.session.restoreVolumeDb(db, done)

        override fun floorDb(): Double = app.limitsStore.limits.value.floorDb
    }

    private val hold = MediaVolumeHold(
        media,
        dacVolume,
        MainScheduler(main),
        onBelowFloor = { Toast.makeText(app, R.string.keys_hold_below_floor, Toast.LENGTH_LONG).show() },
    ) { status ->
        holdStatus.value = status
        // Told as it happens; the help text keeps the full message.
        if (status.gaveUp()) Toast.makeText(app, R.string.keys_hold_toast, Toast.LENGTH_LONG).show()
    }

    private val switch = ServiceSwitch(start = ::startService, stop = ::stopService)

    // The app's visibility, for the session (its idle close) and the keys
    // service. One count for both: activity instances overlap (on the
    // OnePlus 15 a new MainActivity resumed at 18:51:33.850 and the old
    // one's onStop came at 18:51:34.143, which used to tell the session
    // the app was hidden while it was on screen).
    private val visibility = VisibleCount { visible ->
        app.session.setVisible(visible)
        wiring.onVisible(visible)
    }
    private val wiring = KeysWiring(remote, switch, hold) { why ->
        Toast.makeText(app, app.getString(R.string.keys_released, why), Toast.LENGTH_LONG).show()
    }

    /** Key presses and bar drags, foreground and background; left to Android while [wiring] has released them. */
    val keys = wiring.volumeKeys(writes, ::recheckRoute, ::adjustMedia)

    init {
        app.registerActivityLifecycleCallbacks(this)
        scope.launch { app.limitsStore.limits.collect(remote::onLimits) }
        scope.launch { app.views.collect(wiring::onView) }
        scope.launch { app.views.map { it.phase }.distinctUntilChanged().collect { recheckRoute() } }
        watchAudio()
        onAudioChanged()
    }

    /** From the activity's onKeyDown and onKeyUp: true when the key went to the DAC. */
    fun onKeyEvent(event: KeyEvent): Boolean = keys.onKey(event.keyCode, event.action)

    /** A [KeyService] instance is in the foreground with its media session's [bar]. */
    internal fun onServiceStarted(bar: VolumeBar) {
        slot.connect(bar)
        backgroundOn.value = true
    }

    /** The token of the newest start, for the service to report its end with. */
    internal fun serviceToken(): Long = switch.token

    /** A [KeyService] instance ended; [token] is the last start it received (0 if none). */
    internal fun onServiceStopped(bar: VolumeBar, token: Long) {
        slot.disconnect(bar)
        switch.onStopped(token)
        if (token == switch.token) backgroundOn.value = false
    }

    /** A [KeyService] instance couldn't go to the foreground. */
    internal fun onServiceFailed(why: String) {
        switch.onStartFailed()
        backgroundOn.value = false
        Toast.makeText(app, app.getString(R.string.keys_background_off, why), Toast.LENGTH_LONG).show()
    }

    private fun e50() = usb.deviceList.values.firstOrNull { it.vendorId == E50.VENDOR_ID && it.productId == E50.PRODUCT_ID }

    private fun dacReady(): Boolean = e50()?.let(usb::hasPermission) ?: false

    private fun appFocused(): Boolean = shownActivity?.hasWindowFocus() ?: false

    /** Re-checks where media plays; true when the keys go to the DAC. */
    private fun recheckRoute(): Boolean = keysRoute.recheck()

    private fun onAudioChanged() {
        recheckRoute()
        hold.onAudioChanged()
    }

    /** A press for media volume (media plays elsewhere): what Android does with the key when no session takes it. */
    private fun adjustMedia(direction: Int) {
        val adjust = if (direction > 0) AudioManager.ADJUST_RAISE else AudioManager.ADJUST_LOWER
        audio.adjustStreamVolume(AudioManager.STREAM_MUSIC, adjust, AudioManager.FLAG_SHOW_UI)
    }

    @SuppressLint("InlinedApi") // RECEIVER_NOT_EXPORTED is ignored before Android 13, as it should be here.
    private fun watchAudio() {
        audio.registerAudioDeviceCallback(
            object : AudioDeviceCallback() {
                override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) = onAudioChanged()

                override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) = onAudioChanged()
            },
            main,
        )
        // The system audio route (Bluetooth, wired, USB) changing, with no
        // device added or removed. Called on the main thread.
        app.getSystemService(MediaRouter::class.java).addCallback(
            MediaRouter.ROUTE_TYPE_LIVE_AUDIO,
            object : MediaRouter.SimpleCallback() {
                override fun onRouteSelected(router: MediaRouter, type: Int, info: MediaRouter.RouteInfo) = onAudioChanged()

                override fun onRouteChanged(router: MediaRouter, info: MediaRouter.RouteInfo) = onAudioChanged()
            },
        )
        audio.registerAudioPlaybackCallback(
            object : AudioManager.AudioPlaybackCallback() {
                override fun onPlaybackConfigChanged(configs: MutableList<AudioPlaybackConfiguration>) = onAudioChanged()
            },
            main,
        )
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(c: Context, intent: Intent) = onAudioChanged()
        }
        // Sent by the system only; not exported, so no other app can send it here.
        app.registerReceiver(receiver, IntentFilter(VOLUME_CHANGED), null, main, Context.RECEIVER_NOT_EXPORTED)
    }

    private fun startService() {
        // The connectedDevice type's prerequisite. Checked before starting,
        // because a service that stops before startForeground crashes the app.
        if (!dacReady()) {
            onServiceFailed("no USB permission")
            return
        }
        shownActivity?.let(::askForNotifications)
        try {
            app.startForegroundService(Intent(app, KeyService::class.java))
        } catch (e: IllegalStateException) {
            // ForegroundServiceStartNotAllowedException (Android 12+) is
            // one; the app becoming visible again tries again.
            Log.w(TAG, "keys service not started", e)
            onServiceFailed(e.javaClass.simpleName)
        }
    }

    private fun stopService() {
        app.stopService(Intent(app, KeyService::class.java))
    }

    /**
     * Android 13 and later only show the service's notification with the
     * user's permission. The service runs either way, so it's asked once,
     * the first time the service starts, and never again.
     */
    private fun askForNotifications(activity: Activity) {
        if (Build.VERSION.SDK_INT < 33) return
        if (app.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) return
        val prefs = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        if (prefs.getBoolean(ASKED_NOTIFICATIONS, false)) return
        prefs.edit().putBoolean(ASKED_NOTIFICATIONS, true).apply()
        activity.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), NOTIFICATIONS_REQUEST)
    }

    override fun onActivityStarted(activity: Activity) {
        shownActivity = activity
        activity.window.decorView.viewTreeObserver.addOnWindowFocusChangeListener(focus)
        visibility.onStarted()
    }

    override fun onActivityStopped(activity: Activity) {
        activity.window.decorView.viewTreeObserver.removeOnWindowFocusChangeListener(focus)
        if (shownActivity === activity) shownActivity = null
        visibility.onStopped()
    }

    override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit

    override fun onActivityResumed(activity: Activity) = Unit

    override fun onActivityPaused(activity: Activity) = Unit

    override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit

    override fun onActivityDestroyed(activity: Activity) = Unit
}
