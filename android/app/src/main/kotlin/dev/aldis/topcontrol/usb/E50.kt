package dev.aldis.topcontrol.usb

/**
 * USB identity of the TOPPING E50 II, and the one interface the app uses.
 * res/xml/device_filter.xml names the same IDs in decimal for the attach
 * intent filter (DeviceFilterTest keeps the two in step).
 */
object E50 {
    const val VENDOR_ID = 0x152a
    const val PRODUCT_ID = 0x8750

    /**
     * The HID control interface. The app claims this one only: interface 2
     * (DFU) and interface 4 (media keys) are never claimed or opened.
     */
    const val CONTROL_INTERFACE = 3
}
