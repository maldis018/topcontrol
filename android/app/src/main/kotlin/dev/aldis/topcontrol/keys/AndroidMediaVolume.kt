package dev.aldis.topcontrol.keys

import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.util.Log

/**
 * [MediaVolume] over AudioManager. The route counts as the E50 II only when
 * all of these hold: Android 13 or later (the first with a public way to
 * ask which device media plays to), media plays to a USB audio device,
 * it's the only USB audio output, and the E50 II is attached with USB
 * permission ([dacReady], from UsbManager by vendor and product ID). AudioDeviceInfo carries no USB
 * IDs, so the attached DAC stands in for them; the phone has one USB-C port.
 * Anything else is "not the DAC", and the hold leaves media volume alone.
 */
class AndroidMediaVolume(
    private val audio: AudioManager,
    private val dacReady: () -> Boolean,
) : MediaVolume {
    companion object {
        private const val TAG = "MediaVolume"
        private val USB_TYPES = setOf(AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_USB_HEADSET)
        private val MEDIA = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build()
    }

    private fun dacDevice(): AudioDeviceInfo? {
        if (Build.VERSION.SDK_INT < 33 || !dacReady()) return null
        val usbOutputs = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).filter { it.type in USB_TYPES }
        if (usbOutputs.size != 1) return null
        val only = usbOutputs.single()
        return audio.getAudioDevicesForAttributes(MEDIA).firstOrNull { it.id == only.id }
    }

    override fun routeIsDac(): Boolean = dacDevice() != null

    override fun isFixed(): Boolean = audio.isVolumeFixed

    override fun index(): Int = audio.getStreamVolume(AudioManager.STREAM_MUSIC)

    override fun maxIndex(): Int = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC)

    override fun dbAt(index: Int): Double {
        val device = dacDevice() ?: return Double.NaN
        // dacDevice() only returns these two types; named here for the API's type check.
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
            // index back and reports it as held.
            Log.w(TAG, "media volume change refused", e)
        }
    }
}
