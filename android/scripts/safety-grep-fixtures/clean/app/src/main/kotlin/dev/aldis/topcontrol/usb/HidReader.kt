// Clean fixture: the reader may queue requests and transfer.
class HidReader {
    val r = UsbRequest()
    fun read(buf: ByteArray) = conn.bulkTransfer(inEp, buf, 64, 100)
}
