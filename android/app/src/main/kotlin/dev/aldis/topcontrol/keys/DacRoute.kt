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
     * Where media stands for the volume keys, for [KeysRoute]:
     * - [RouteSample.NO_DAC] without the DAC attached and permitted;
     * - [RouteSample.ON_DAC] when media's route is the DAC ([pick]), or
     *   always before Android 13, where the route can't be told;
     * - otherwise [RouteSample.PLAYING_ELSEWHERE] while media is playing
     *   ([musicActive]), else [RouteSample.IDLE_ELSEWHERE].
     *
     * A Bluetooth device being connected, or being the communication
     * device, doesn't matter; only media's own route does.
     */
    fun sample(
        sdk: Int,
        dacReady: Boolean,
        outputs: List<AudioOutput>,
        mediaIds: () -> List<Int>,
        musicActive: () -> Boolean,
    ): RouteSample = when {
        !dacReady -> RouteSample.NO_DAC
        sdk < MIN_SDK || pick(sdk, dacReady, outputs, mediaIds) != null -> RouteSample.ON_DAC
        musicActive() -> RouteSample.PLAYING_ELSEWHERE
        else -> RouteSample.IDLE_ELSEWHERE
    }
}
