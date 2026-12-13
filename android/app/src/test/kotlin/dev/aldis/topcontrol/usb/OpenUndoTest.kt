package dev.aldis.topcontrol.usb

import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test
import java.io.IOException

class OpenUndoTest {
    private val calls = mutableListOf<String>()

    /** Opens with three undo steps (close, release, free) and then throws [failure]. */
    private fun failingOpen(failure: Throwable): Throwable = try {
        withUndo<Unit> { undo ->
            undo.push { calls += "close" }
            undo.push { calls += "release" }
            undo.push { calls += "free" }
            throw failure
        }
        error("withUndo returned")
    } catch (e: Throwable) {
        e
    }

    /** An Error (native library load) undoes the open, newest step first, and is rethrown. */
    @Test
    fun errorUndoesNewestFirst() {
        val failure = UnsatisfiedLinkError("libtopctl_android.so")
        assertSame(failure, failingOpen(failure))
        assertEquals(listOf("free", "release", "close"), calls)
    }

    /** An ordinary exception (claim failed) undoes the open too. */
    @Test
    fun exceptionUndoes() {
        failingOpen(IOException("claimInterface failed"))
        assertEquals(listOf("free", "release", "close"), calls)
    }

    /** A successful open undoes nothing. */
    @Test
    fun successUndoesNothing() {
        assertEquals(7, withUndo { undo -> undo.push { calls += "close" }; 7 })
        assertEquals(emptyList<String>(), calls)
    }

    /** An undo step that throws doesn't stop the others; its failure rides along as suppressed. */
    @Test
    fun failingStepDoesNotStopTheRest() {
        val failure = IOException("claimInterface failed")
        val thrown = try {
            withUndo<Unit> { undo ->
                undo.push { calls += "close" }
                undo.push { throw IllegalStateException("release failed") }
                throw failure
            }
            error("withUndo returned")
        } catch (e: Throwable) {
            e
        }
        assertSame(failure, thrown)
        assertEquals(listOf("close"), calls)
        assertEquals("release failed", thrown.suppressed.single().message)
    }
}
