// Not even the pipe may make control requests.
class DacPipe {
    val address = 0x02
    fun send(frame: ByteArray) = conn.controlTransfer(0x21, 0x09, 0, 3, frame, 16, 100)
}
