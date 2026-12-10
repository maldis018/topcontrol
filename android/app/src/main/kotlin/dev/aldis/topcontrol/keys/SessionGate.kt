package dev.aldis.topcontrol.keys

/** Whether the keys' media session is active, as [SessionGate] sets it. */
fun interface SessionActivation {
    fun setActive(active: Boolean)
}

/**
 * Keeps the keys' media session active only while the keys go to the DAC
 * ([KeysRoute]). Once KeysRoute gives the keys to the phone (media's
 * route elsewhere, Bluetooth earbuds say) the session is inactive, so
 * Android sends the volume keys to media volume as usual and the earbuds
 * can be turned down. Coming
 * back to the DAC activates it and re-asserts it, so it's the session the
 * keys go to again. Main thread only.
 *
 * The service keeps running while the DAC stays attached: Android doesn't
 * let a foreground service start from the background, so stopping it here
 * would leave the keys off until the app is opened again.
 */
class SessionGate(private val session: SessionActivation, private val reassert: () -> Unit) {
    private var active = false

    fun onRoute(keysOnDac: Boolean) {
        if (keysOnDac == active) return
        active = keysOnDac
        session.setActive(keysOnDac)
        if (keysOnDac) reassert()
    }
}
