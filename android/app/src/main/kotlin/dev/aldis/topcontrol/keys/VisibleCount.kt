package dev.aldis.topcontrol.keys

/**
 * Whether any of the app's activities is started, from their onStart and
 * onStop. Two instances can overlap (a new one started before the old
 * one's stop arrives), so this counts rather than taking the last call:
 * a late stop from an old instance must not tell the session the app is
 * hidden while it's on screen, or the session would close as idle in
 * front of the user. Main thread only.
 */
class VisibleCount(private val onChange: (Boolean) -> Unit) {
    private var started = 0

    fun onStarted() {
        if (started++ == 0) onChange(true)
    }

    fun onStopped() {
        // A stop with no start counted (registered after it started) can't make it hidden twice.
        if (started == 0) return
        if (--started == 0) onChange(false)
    }
}
