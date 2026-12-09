package dev.aldis.topcontrol.keys

import dev.aldis.topcontrol.session.Phase
import org.junit.Assert.assertEquals
import org.junit.Test

class ServiceSwitchTest {
    private val calls = mutableListOf<String>()
    private val switch = ServiceSwitch(start = { calls += "start" }, stop = { calls += "stop" })

    /** An attached DAC starts the service only once the app is visible (a background start isn't allowed). */
    @Test
    fun startsOnlyWhileVisible() {
        switch.onPhase(Phase.DISCONNECTED)
        assertEquals(emptyList<String>(), calls)
        switch.onVisible(true)
        assertEquals(listOf("start"), calls)
    }

    /** No DAC, or no USB permission (the service type's prerequisite), starts nothing. */
    @Test
    fun noDacOrNoPermissionStartsNothing() {
        switch.onVisible(true)
        switch.onPhase(Phase.NO_DEVICE)
        switch.onPhase(Phase.NEEDS_PERMISSION)
        assertEquals(emptyList<String>(), calls)
    }

    /** A detach stops the service, even with the app in the background. */
    @Test
    fun detachStopsItWhileHidden() {
        switch.onVisible(true)
        switch.onPhase(Phase.CONNECTED)
        switch.onVisible(false)
        switch.onPhase(Phase.NO_DEVICE)
        assertEquals(listOf("start", "stop"), calls)
    }

    /** Phase changes while it runs (idle close, reconnect) neither restart nor stop it. */
    @Test
    fun runsOnceThroughSessionChanges() {
        switch.onVisible(true)
        switch.onPhase(Phase.CONNECTING)
        switch.onPhase(Phase.CONNECTED)
        switch.onPhase(Phase.DISCONNECTED)
        switch.onVisible(false)
        switch.onVisible(true)
        assertEquals(listOf("start"), calls)
    }

    /** After the service stopped on its own, the next time the app is visible starts it again. */
    @Test
    fun stoppedServiceStartsAgainWhenVisible() {
        switch.onVisible(true)
        switch.onPhase(Phase.CONNECTED)
        switch.onStopped(switch.token)
        switch.onVisible(false)
        switch.onVisible(true)
        assertEquals(listOf("start", "start"), calls)
    }

    /** A late end from an older instance doesn't mark the newer one stopped (no second start for it). */
    @Test
    fun lateEndOfAnOldInstanceIsIgnored() {
        switch.onVisible(true)
        switch.onPhase(Phase.CONNECTED)
        val first = switch.token
        switch.onPhase(Phase.NO_DEVICE)
        switch.onPhase(Phase.CONNECTED)
        switch.onStopped(first)
        switch.onVisible(false)
        switch.onVisible(true)
        assertEquals(listOf("start", "stop", "start"), calls)
    }

    /** A failed start isn't retried on every view, only when the app is visible again. */
    @Test
    fun failedStartWaitsForTheAppToShowAgain() {
        switch.onVisible(true)
        switch.onPhase(Phase.CONNECTED)
        switch.onStartFailed()
        switch.onPhase(Phase.DISCONNECTED)
        switch.onPhase(Phase.CONNECTED)
        assertEquals(listOf("start"), calls)
        switch.onVisible(false)
        switch.onVisible(true)
        assertEquals(listOf("start", "start"), calls)
    }

    /** A failed start is retried after the DAC is plugged in again. */
    @Test
    fun failedStartIsRetriedAfterAReplug() {
        switch.onVisible(true)
        switch.onPhase(Phase.CONNECTED)
        switch.onStartFailed()
        switch.onPhase(Phase.NO_DEVICE)
        switch.onPhase(Phase.DISCONNECTED)
        assertEquals(listOf("start", "start"), calls)
    }

    /** Releasing the keys stops the service and keeps it stopped until the app is shown again. */
    @Test
    fun releaseStopsUntilTheAppShowsAgain() {
        switch.onVisible(true)
        switch.onPhase(Phase.CONNECTED)
        switch.release()
        switch.onPhase(Phase.DISCONNECTED)
        assertEquals(listOf("start", "stop"), calls)
        switch.onVisible(false)
        switch.onVisible(true)
        assertEquals(listOf("start", "stop", "start"), calls)
    }
}
