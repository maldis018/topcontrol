package dev.aldis.topcontrol.keys

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.util.Log

/** [MediaVolume] over AudioManager. Which output counts as the E50 II is [DacRoute.pick]. */
class AndroidMediaVolume(
    private val audio: AudioManager,
    private val ready: () -> Boolean,
    private val focused: () -> Boolean,
) : MediaVolume {
    companion object {
        private const val TAG = "MediaVolume"
        private val MEDIA = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build()
    }

    private fun outputs(): List<AudioOutput> =
        audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).map { AudioOutput(it.id, it.type) }

    // DacRoute only asks for the media devices on Android 13 and later.
    @SuppressLint("NewApi")
    private fun mediaIds(): List<Int> = audio.getAudioDevicesForAttributes(MEDIA).map { it.id }

    private fun dacOutput(): AudioOutput? = DacRoute.pick(Build.VERSION.SDK_INT, ready(), outputs(), ::mediaIds)

    /** Where media is now, for the keys ([DacRoute.sample]). */
    fun routeSample(): RouteSample =
        DacRoute.sample(Build.VERSION.SDK_INT, ready(), outputs(), ::mediaIds, audio::isMusicActive)

    override fun dacReady(): Boolean = ready()

    override fun appFocused(): Boolean = focused()

    override fun routeIsDac(): Boolean = dacOutput() != null

    override fun isFixed(): Boolean = audio.isVolumeFixed

    override fun index(): Int = audio.getStreamVolume(AudioManager.STREAM_MUSIC)

    override fun maxIndex(): Int = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC)

    override fun dbAt(index: Int): Double {
        val device = dacOutput() ?: return Double.NaN
        // Named here for the API's type check; DacRoute only picks these two.
        val type = if (device.type == AudioDeviceInfo.TYPE_USB_HEADSET) {
            AudioDeviceInfo.TYPE_USB_HEADSET
        } else {
            AudioDeviceInfo.TYPE_USB_DEVICE
        }
        return try {
            audio.getStreamVolumeDb(AudioManager.STREAM_MUSIC, index, type).toDouble()
        } catch (e: IllegalArgumentException) {
            Log.w(TAG, "no volume curve for index $index", e)
            Double.NaN
        }
    }

    // No flags: if safe volume holds the raise, Android shows its own
    // warning and keeps the request until the user confirms (the hold then
    // replaces it through setIndex).
    override fun setToMax() = set(maxIndex())

    override fun setIndex(index: Int) = set(index)

    private fun set(index: Int) {
        try {
            audio.setStreamVolume(AudioManager.STREAM_MUSIC, index, 0)
        } catch (e: SecurityException) {
            // Do Not Disturb can refuse volume changes; the hold reads the
            // index back and reports it.
            Log.w(TAG, "media volume change refused", e)
        }
    }
}
