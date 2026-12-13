// Clean fixture: the activity looks only at the action.
class MainActivity : Activity() {
    fun onAttach(i: Intent) = i.action == UsbManager.ACTION_USB_DEVICE_ATTACHED
}
