package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.session.Phase

/**
 * When the keys' foreground service runs: while a DAC is attached and the
 * app has USB permission for it. A `connectedDevice` service needs that
 * permission as its runtime prerequisite on Android 14 and later.
 *
 * Android only lets an app start a foreground service from the
 * background in a few cases, and a USB attach broadcast isn't one, so the
 * service is only started while the app is visible: when the user opens
 * it, or when Android opens it for an attach ("Always open" ticked, or
 * picked in the chooser). Stopping is allowed any time, so a detach stops
 * it from the background.
 *
 * A start that failed isn't retried on every view; only the app becoming
 * visible again or the DAC's attach changing tries again. Each start has
 * a [token]; the service reports its end with the token of the start it
 * last received, so a late end from an older instance is ignored. Main
 * thread only.
 */
class ServiceSwitch(private val start: () -> Unit, private val stop: () -> Unit) {
    private var attached = false
    private var visible = false
    private var running = false
    private var failed = false

    /** Counts starts; the newest start's number. */
    var token = 0L
        private set

    fun onPhase(phase: Phase) {
        val now = phase.dacReady()
        if (now != attached) failed = false
        attached = now
        update()
    }

    fun onVisible(isVisible: Boolean) {
        if (isVisible) failed = false
        visible = isVisible
        update()
    }

    /** The start was refused (by Android, or the USB permission was gone). */
    fun onStartFailed() {
        running = false
        failed = true
    }

    /**
     * Gives the keys back to Android (the DAC isn't answering): stops the
     * service if it runs, and doesn't start it again until the app is
     * visible again or the DAC's attach changes.
     */
    fun release() {
        failed = true
        if (running) {
            running = false
            stop()
        }
    }

    /** The service that last received start [startToken] stopped (the system, the user, or our own stop). */
    fun onStopped(startToken: Long) {
        if (startToken == token) running = false
    }

    private fun update() {
        if (attached && visible && !running && !failed) {
            running = true
            token++
            start()
        } else if (!attached && running) {
            running = false
            stop()
        }
    }
}
