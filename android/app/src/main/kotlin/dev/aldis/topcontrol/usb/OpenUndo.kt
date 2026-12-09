package dev.aldis.topcontrol.usb

/**
 * Undo steps for a half-finished open. [withUndo] runs them, newest first,
 * when the open throws anything, Errors included (a native library that
 * fails to load must not leave interface 3 claimed). Apart from Android's
 * USB classes, so it runs in JVM tests.
 */
class OpenUndo internal constructor() {
    private val steps = ArrayDeque<() -> Unit>()

    /** Adds the step that undoes what the open just did. */
    fun push(step: () -> Unit) {
        steps.addFirst(step)
    }

    /** Runs every step, newest first. One that throws doesn't stop the rest. */
    internal fun runAll(cause: Throwable) {
        for (step in steps) {
            try {
                step()
            } catch (e: Throwable) {
                cause.addSuppressed(e)
            }
        }
    }
}

/** Runs [open]; if it throws, undoes what it did and rethrows. */
fun <T> withUndo(open: (OpenUndo) -> T): T {
    val undo = OpenUndo()
    try {
        return open(undo)
    } catch (e: Throwable) {
        undo.runAll(e)
        throw e
    }
}
