package dev.aldis.topcontrol.keys

import android.media.AudioDeviceInfo

/** An audio output as AudioManager lists it: its ID and AudioDeviceInfo type. */
data class AudioOutput(val id: Int, val type: Int)

/**
 * Which output, if any, is the E50 II playing media: what decides whether
 * the media-volume hold may touch media volume. Plain data, so it's tested.
 */
object DacRoute {
    /** The first Android version with a public way to ask which device media plays to. */
    const val MIN_SDK = 33

    /**
     * The E50 II's output when all of these hold, else null:
     * - [sdk] is at least [MIN_SDK];
     * - the DAC is attached and permitted ([dacReady]; UsbManager, by
     *   vendor and product ID);
     * - exactly one of [outputs] is a USB audio output (AudioDeviceInfo
     *   carries no USB IDs, so the attached DAC stands in for them, and a
     *   second USB output would make that guess unsafe);
     * - media plays to it ([mediaIds], from getAudioDevicesForAttributes).
     */
    fun pick(sdk: Int, dacReady: Boolean, outputs: List<AudioOutput>, mediaIds: () -> List<Int>): AudioOutput? {
        if (sdk < MIN_SDK || !dacReady) return null
        val usb = outputs.filter { it.type == AudioDeviceInfo.TYPE_USB_DEVICE || it.type == AudioDeviceInfo.TYPE_USB_HEADSET }
        val only = usb.singleOrNull() ?: return null
        return only.takeIf { it.id in mediaIds() }
    }

    /**
     * Whether the volume keys go to the DAC: it's attached and permitted
     * ([dacReady]) and, from Android 13, media plays to it ([pick]). A
     * Bluetooth device being connected, or being the communication device,
     * doesn't matter; only where media plays does. Before Android 13 the
     * route can't be told, so the attached DAC alone decides.
     */
    fun keysOnDac(sdk: Int, dacReady: Boolean, outputs: List<AudioOutput>, mediaIds: () -> List<Int>): Boolean =
        dacReady && (sdk < MIN_SDK || pick(sdk, dacReady, outputs, mediaIds) != null)
}
