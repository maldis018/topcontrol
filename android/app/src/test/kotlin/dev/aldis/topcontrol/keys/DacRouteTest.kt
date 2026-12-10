package dev.aldis.topcontrol.keys

import android.media.AudioDeviceInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class DacRouteTest {
    private val usb = AudioOutput(7, AudioDeviceInfo.TYPE_USB_HEADSET)
    private val speaker = AudioOutput(2, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
    private val earbuds = AudioOutput(9, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP)
    private val headset = AudioOutput(10, AudioDeviceInfo.TYPE_BLUETOOTH_SCO)

    private fun pick(
        sdk: Int = 37,
        ready: Boolean = true,
        outputs: List<AudioOutput> = listOf(speaker, usb),
        media: List<Int> = listOf(usb.id),
    ) = DacRoute.pick(sdk, ready, outputs) { media }

    private fun sample(
        sdk: Int = 37,
        ready: Boolean = true,
        outputs: List<AudioOutput> = listOf(speaker, usb),
        media: List<Int> = listOf(usb.id),
        playing: Boolean = true,
    ) = DacRoute.sample(sdk, ready, outputs, { media }) { playing }

    /** The one USB output, with the DAC attached and media playing to it, is the DAC. */
    @Test
    fun theOnlyUsbOutputPlayingMediaIsTheDac() {
        assertEquals(usb, pick())
        val device = AudioOutput(7, AudioDeviceInfo.TYPE_USB_DEVICE)
        assertEquals(device, pick(outputs = listOf(device), media = listOf(7)))
    }

    /** Before Android 13 there's no public way to ask, so it's never the DAC. */
    @Test
    fun olderAndroidIsNeverTheDac() {
        assertNull(pick(sdk = 32))
    }

    /** With the DAC unplugged or not permitted, a USB output isn't taken for it. */
    @Test
    fun withoutTheDacItIsNotTheDac() {
        assertNull(pick(ready = false))
    }

    /** Media playing elsewhere (Bluetooth, the speaker) is not the DAC route. */
    @Test
    fun mediaElsewhereIsNotTheDac() {
        assertNull(pick(outputs = listOf(speaker, usb, earbuds), media = listOf(earbuds.id)))
    }

    /** With two USB outputs the attached DAC can't stand in for the IDs, so neither is taken. */
    @Test
    fun twoUsbOutputsAreAmbiguous() {
        assertNull(pick(outputs = listOf(usb, AudioOutput(8, AudioDeviceInfo.TYPE_USB_DEVICE)), media = listOf(usb.id)))
    }

    /** Only USB types count: a non-USB output playing media isn't the DAC. */
    @Test
    fun onlyUsbTypesCount() {
        assertNull(pick(outputs = listOf(speaker), media = listOf(speaker.id)))
    }

    /** From Android 13 the keys follow media's route: the DAC, or another device that media is playing to. */
    @Test
    fun samplesFollowMediasRoute() {
        assertEquals(RouteSample.ON_DAC, sample())
        assertEquals(RouteSample.PLAYING_ELSEWHERE, sample(outputs = listOf(speaker, usb, earbuds), media = listOf(earbuds.id)))
    }

    /** Media routed elsewhere with nothing playing (a pause, a track change) is told apart from media playing there. */
    @Test
    fun nothingPlayingElsewhereIsIdle() {
        assertEquals(
            RouteSample.IDLE_ELSEWHERE,
            sample(outputs = listOf(speaker, usb, earbuds), media = listOf(earbuds.id), playing = false),
        )
    }

    /**
     * Bluetooth connected, and earbuds the communication device, while
     * media still plays to the E50 II (seen on the OnePlus 15): the keys
     * stay with the DAC.
     */
    @Test
    fun bluetoothConnectedButMediaOnTheDacKeepsTheKeys() {
        assertEquals(RouteSample.ON_DAC, sample(outputs = listOf(speaker, earbuds, headset, usb), media = listOf(usb.id)))
    }

    /** Before Android 13 the route can't be told: the keys are the DAC's whenever it's attached and permitted. */
    @Test
    fun olderAndroidKeysFollowTheAttachedDac() {
        assertEquals(RouteSample.ON_DAC, sample(sdk = 32, outputs = listOf(speaker, earbuds), media = listOf(earbuds.id)))
        assertEquals(RouteSample.NO_DAC, sample(sdk = 32, ready = false))
    }

    /** With the DAC unplugged or not permitted, the keys are the phone's, even with a USB output playing media. */
    @Test
    fun withoutTheDacTheKeysAreThePhones() {
        assertEquals(RouteSample.NO_DAC, sample(ready = false))
    }
}
