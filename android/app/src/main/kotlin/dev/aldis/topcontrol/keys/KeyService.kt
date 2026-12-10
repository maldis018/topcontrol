package dev.aldis.topcontrol.keys

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.AudioManager
import android.media.AudioPlaybackConfiguration
import android.media.VolumeProvider
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import dev.aldis.topcontrol.MainActivity
import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.TopControlApp

/**
 * Keeps the volume keys working in the background while the DAC is
 * attached: a `connectedDevice` foreground service holding a MediaSession
 * with a remote absolute VolumeProvider (spike 2). Android sends the volume
 * keys to the most recently PLAYING session, so [Reasserter] keeps this one
 * on top. It plays nothing and never requests audio focus, so the music
 * app keeps playing and keeps its media buttons.
 *
 * The notification is plain (no MediaStyle), so no empty player appears in
 * Quick Settings or on the lock screen. Not exported, no intent filter:
 * only the app's [KeysController] starts and stops it, and it takes no
 * commands. It holds no HID session; the session opens on a press.
 *
 * The service runs while the DAC is attached and permitted, but its media
 * session is active only while the keys go to the DAC ([SessionGate],
 * following [KeysRoute]): media's route the DAC, with a route moving
 * elsewhere (Bluetooth earbuds, say, playing or not) giving the keys to
 * the phone after [KeysRoute.RELEASE_AFTER_MS], so a flap doesn't.
 */
class KeyService : Service() {
    companion object {
        private const val TAG = "KeyService"
        private const val CHANNEL = "keys"
        private const val NOTIFICATION_ID = 1
    }

    private val main = Handler(Looper.getMainLooper())
    private lateinit var controller: KeysController
    private lateinit var session: MediaSession
    private lateinit var audio: AudioManager
    private lateinit var reasserter: Reasserter
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var watching = false
    private var token = 0L

    private val playback = object : AudioManager.AudioPlaybackCallback() {
        override fun onPlaybackConfigChanged(configs: MutableList<AudioPlaybackConfiguration>) =
            reasserter.onPlaybackChanged()
    }

    /** The system volume bar: one provider per scale, since a provider's max is fixed. */
    private val bar = object : VolumeBar {
        var provider: VolumeProvider? = null
            private set

        override fun install(max: Int, current: Int) {
            val keys = controller.keys
            val p = object : VolumeProvider(VOLUME_CONTROL_ABSOLUTE, max, current) {
                override fun onAdjustVolume(direction: Int) = keys.onAdjustVolume(direction)

                override fun onSetVolumeTo(volume: Int) = keys.onSetVolumeTo(volume)
            }
            provider = p
            session.setPlaybackToRemote(p)
        }

        override fun show(current: Int) {
            provider?.currentVolume = current
        }
    }

    override fun onCreate() {
        super.onCreate()
        controller = (application as TopControlApp).keys
        audio = getSystemService(AudioManager::class.java)
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, getString(R.string.keys_channel_name), NotificationManager.IMPORTANCE_LOW)
                .apply { description = getString(R.string.keys_channel_description) },
        )
        session = MediaSession(this, "TopControl")
        reasserter = Reasserter(MainScheduler(main), ::setPlaying)
        // Foreground first: a service started with startForegroundService
        // that stops before calling startForeground crashes the app. The
        // controller checked the USB permission (this type's prerequisite)
        // before starting, so this only fails if it went in between.
        try {
            startForeground(NOTIFICATION_ID, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        } catch (e: RuntimeException) {
            Log.w(TAG, "could not go foreground", e)
            controller.onServiceFailed(e.javaClass.simpleName)
            stopSelf()
            return
        }
        // The session only hands volume changes to its provider while it
        // has a callback. This one does nothing with media buttons.
        session.setCallback(object : MediaSession.Callback() {}, main)
        controller.onServiceStarted(bar)
        if (bar.provider == null) {
            // Without a remote provider an active, PLAYING session would
            // take the keys for Android's own media volume. The limits are
            // read before the controller exists, so this shouldn't happen.
            Log.e(TAG, "no volume scale yet; not taking the keys")
            stopSelf()
            return
        }
        audio.registerAudioPlaybackCallback(playback, main)
        watching = true
        val gate = SessionGate({ session.isActive = it }, reasserter::reassert)
        scope.launch { controller.keysOnDac.collect(gate::onRoute) }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Every start reaches this instance, so it reports its end with the newest one's token.
        token = controller.serviceToken()
        return START_NOT_STICKY
    }

    private fun setPlaying(playing: Boolean) {
        session.setPlaybackState(
            PlaybackState.Builder()
                .setState(if (playing) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED, 0, if (playing) 1f else 0f)
                .setActions(PlaybackState.ACTION_PLAY_PAUSE)
                .build(),
        )
    }

    private fun notification(): Notification {
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE,
        )
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_lock_silent_mode_off)
            .setContentTitle(getString(R.string.keys_notification_title))
            .setContentText(getString(R.string.keys_notification_text))
            .setContentIntent(open)
            .setOngoing(true)
            .build()
    }

    override fun onDestroy() {
        scope.cancel()
        reasserter.stop()
        if (watching) audio.unregisterAudioPlaybackCallback(playback)
        controller.onServiceStopped(bar, token)
        session.isActive = false
        session.release()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
