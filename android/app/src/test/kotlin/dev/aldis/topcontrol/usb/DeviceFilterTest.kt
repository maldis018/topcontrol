package dev.aldis.topcontrol.usb

import org.junit.Assert.assertEquals
import org.junit.Test
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

class DeviceFilterTest {
    /** The attach filter in res/xml names the same DAC that the app looks up through UsbManager. */
    @Test
    fun attachFilterMatchesTheLookup() {
        // Gradle runs unit tests from the module directory.
        val xml = File("src/main/res/xml/device_filter.xml")
        val devices = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(xml)
            .getElementsByTagName("usb-device")
        assertEquals(1, devices.length)
        val el = devices.item(0).attributes
        assertEquals(E50.VENDOR_ID, el.getNamedItem("vendor-id").nodeValue.toInt())
        assertEquals(E50.PRODUCT_ID, el.getNamedItem("product-id").nodeValue.toInt())
    }
}
