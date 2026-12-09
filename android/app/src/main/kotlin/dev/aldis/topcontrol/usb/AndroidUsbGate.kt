package dev.aldis.topcontrol.usb

import android.annotation.SuppressLint
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbManager
import android.os.Build
import dev.aldis.topcontrol.session.DacTarget
import dev.aldis.topcontrol.session.SessionOwner
import dev.aldis.topcontrol.session.UsbGate

/**
 * Finds the DAC through [UsbManager] and asks for permission. The device is
 * always looked up in [UsbManager.getDeviceList], never taken from an
 * intent, so another app can't hand the session a device of its choosing.
 */
class AndroidUsbGate(private val context: Context) : UsbGate {
    companion object {
        private const val ACTION_PERMISSION = "dev.aldis.topcontrol.USB_PERMISSION"
    }

    private val usb: UsbManager = context.getSystemService(UsbManager::class.java)

    val manager: UsbManager get() = usb

    override fun find(): DacTarget? = usb.deviceList.values
        .firstOrNull { it.vendorId == E50.VENDOR_ID && it.productId == E50.PRODUCT_ID }
        ?.let { DacTarget(it.deviceName) }

    override fun hasPermission(target: DacTarget): Boolean =
        usb.deviceList[target.name]?.let(usb::hasPermission) ?: false

    override fun requestPermission(target: DacTarget) {
        val dev = usb.deviceList[target.name] ?: return
        // Explicit (package-scoped) and mutable: the system adds the device
        // and the answer to it. Android 14 and later require both.
        val intent = Intent(ACTION_PERMISSION).setPackage(context.packageName)
        val pending = PendingIntent.getBroadcast(context, 0, intent, PendingIntent.FLAG_MUTABLE)
        usb.requestPermission(dev, pending)
    }

    /**
     * Routes the permission answer and the attach and detach broadcasts to
     * [owner]. The receiver isn't exported: the permission broadcast comes
     * from our own PendingIntent, and attach and detach are protected system
     * broadcasts. Before Android 13 the flag is ignored, which is why
     * [SessionOwner.onPermissionResult] checks the permission again instead
     * of trusting the broadcast.
     */
    @SuppressLint("InlinedApi")
    fun register(owner: SessionOwner) {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(c: Context, intent: Intent) {
                when (intent.action) {
                    ACTION_PERMISSION -> owner.onPermissionResult()
                    UsbManager.ACTION_USB_DEVICE_ATTACHED -> owner.onAttached()
                    UsbManager.ACTION_USB_DEVICE_DETACHED -> owner.onDetached(intent.usbDevice()?.deviceName)
                }
            }
        }
        val filter = IntentFilter().apply {
            addAction(ACTION_PERMISSION)
            addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED)
            addAction(UsbManager.ACTION_USB_DEVICE_DETACHED)
        }
        context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
    }

    private fun Intent.usbDevice(): UsbDevice? =
        if (Build.VERSION.SDK_INT >= 33) {
            getParcelableExtra(UsbManager.EXTRA_DEVICE, UsbDevice::class.java)
        } else {
            @Suppress("DEPRECATION")
            getParcelableExtra(UsbManager.EXTRA_DEVICE)
        }
}
