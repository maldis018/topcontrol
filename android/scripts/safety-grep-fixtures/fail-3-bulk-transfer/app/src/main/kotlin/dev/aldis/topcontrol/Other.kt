class Other {
    fun read(buf: ByteArray) = conn.bulkTransfer(ep, buf, 64, 100)
}
