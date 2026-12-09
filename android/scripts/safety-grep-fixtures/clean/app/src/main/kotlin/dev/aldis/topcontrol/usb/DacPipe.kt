// Clean fixture: the write pipe may name the OUT endpoint and send.
class DacPipe {
    val address = 0x02
    val dir = UsbConstants.USB_DIR_OUT
    fun send(frame: ByteArray) = conn.bulkTransfer(out, frame, 16, 100)
}
