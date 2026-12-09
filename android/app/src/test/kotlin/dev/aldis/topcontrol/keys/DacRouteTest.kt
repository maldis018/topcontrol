package dev.aldis.topcontrol.keys

import android.media.AudioDeviceInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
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

    private fun keys(
        sdk: Int = 37,
        ready: Boolean = true,
        outputs: List<AudioOutput> = listOf(speaker, usb),
        media: List<Int> = listOf(usb.id),
    ) = DacRoute.keysOnDac(sdk, ready, outputs) { media }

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

    /** From Android 13 the keys are the DAC's while media plays to it, and the phone's while it plays elsewhere. */
    @Test
    fun keysFollowWhereMediaPlays() {
        assertTrue(keys())
        assertFalse(keys(outputs = listOf(speaker, usb, earbuds), media = listOf(earbuds.id)))
    }

    /**
     * Bluetooth connected, and earbuds the communication device, while
     * media still plays to the E50 II (seen on the OnePlus 15): the keys
     * stay with the DAC.
     */
    @Test
    fun bluetoothConnectedButMediaOnTheDacKeepsTheKeys() {
        assertTrue(keys(outputs = listOf(speaker, earbuds, headset, usb), media = listOf(usb.id)))
    }

    /** Before Android 13 the route can't be told: the keys are the DAC's whenever it's attached and permitted. */
    @Test
    fun olderAndroidKeysFollowTheAttachedDac() {
        assertTrue(keys(sdk = 32, outputs = listOf(speaker, earbuds), media = listOf(earbuds.id)))
        assertFalse(keys(sdk = 32, ready = false))
    }

    /** With the DAC unplugged or not permitted, the keys are the phone's, even with a USB output playing media. */
    @Test
    fun withoutTheDacTheKeysAreThePhones() {
        assertFalse(keys(ready = false))
    }
}
