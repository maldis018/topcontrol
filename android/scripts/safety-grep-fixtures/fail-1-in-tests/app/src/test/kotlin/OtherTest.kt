class OtherTest {
    fun poke() = conn.controlTransfer(0x21, 0x09, 0, 3, buf, 16, 100)
}
