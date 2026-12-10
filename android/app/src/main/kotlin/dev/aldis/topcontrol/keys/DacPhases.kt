package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.session.Phase

/**
 * A DAC is attached and the app has USB permission for it: connecting,
 * connected, or with the session closed (idle, lost, failed to open). The
 * keys are the DAC's then, and the keys service may run.
 */
fun Phase.dacReady(): Boolean = this == Phase.CONNECTING || this == Phase.CONNECTED || this == Phase.DISCONNECTED
