package dev.aldis.topcontrol.settings

import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.PreferenceDataStoreFactory
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.doublePreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.emptyPreferences
import dev.aldis.topcontrol.ffi.VolumeLimits
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.IOException

/**
 * The real normalizer is Rust's and needs the native library, which JVM
 * tests don't load (its own tests are in topctl-android). This stand-in
 * has the same shape: both values held to the scale, the floor kept below
 * the ceiling, the jump limit's number held to 1 to 30 dB.
 */
private fun fakeNormalize(l: VolumeLimits): VolumeLimits {
    val ceiling = l.ceilingDb.coerceIn(-98.0, 0.0)
    return l.copy(
        floorDb = l.floorDb.coerceIn(-99.0, ceiling - 1.0),
        ceilingDb = ceiling,
        maxJumpDb = l.maxJumpDb.coerceIn(1.0, 30.0),
    )
}

private val DEFAULTS = VolumeLimits(-61.0, -21.0)

class LimitsStoreTest {
    @get:Rule
    val dir = TemporaryFolder()
    private lateinit var scope: CoroutineScope
    private lateinit var store: DataStore<Preferences>

    @Before
    fun setUp() {
        scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        store = PreferenceDataStoreFactory.create(scope = scope, produceFile = { dir.root.resolve("limits.preferences_pb") })
    }

    @After
    fun tearDown() = scope.cancel()

    private fun open(from: DataStore<Preferences> = store, log: (String) -> Unit = {}) =
        LimitsStore.open(from, ::fakeNormalize, { DEFAULTS }, log)

    /** With nothing saved the limits are the defaults, not a zero or a missing value. */
    @Test
    fun defaultsWhenNothingIsSaved() {
        assertEquals(DEFAULTS, open().limits.value)
    }

    /** What was saved is what the next start reads, before anything else can read the limits. */
    @Test
    fun savedLimitsSurviveARestart() {
        runBlocking { open().set(VolumeLimits(-50.0, -30.0)) }
        assertEquals(VolumeLimits(-50.0, -30.0), open().limits.value)
    }

    /** The jump limit, off and with its number, is saved and read back like the floor and ceiling. */
    @Test
    fun jumpLimitSurvivesARestart() {
        val off = VolumeLimits(-50.0, -30.0, jumpLimit = false, maxJumpDb = 3.5)
        runBlocking { open().set(off) }
        assertEquals(off, open().limits.value)
        val on = off.copy(jumpLimit = true, maxJumpDb = 12.0)
        runBlocking { open().set(on) }
        assertEquals(on, open().limits.value)
    }

    /** Limits saved before the jump limit existed read with it on, at the default's number. */
    @Test
    fun limitsSavedBeforeTheJumpLimitReadWithItOn() {
        runBlocking {
            store.edit {
                it[doublePreferencesKey("floor_db")] = -50.0
                it[doublePreferencesKey("ceiling_db")] = -30.0
            }
        }
        val defaults = DEFAULTS.copy(maxJumpDb = 4.0)
        val read = LimitsStore.open(store, ::fakeNormalize, { defaults }).limits.value
        assertEquals(VolumeLimits(-50.0, -30.0, jumpLimit = true, maxJumpDb = 4.0), read)
    }

    /** A save shows, and stores, the normalized values, not what was typed. */
    @Test
    fun setNormalizesBeforeSaving() {
        val limits = open()
        runBlocking { limits.set(VolumeLimits(-10.0, -40.0)) }
        val normalized = VolumeLimits(-41.0, -40.0)
        assertEquals(normalized, limits.limits.value)
        assertEquals(normalized, open().limits.value)
    }

    /** A saved value that is out of range (an older file, a hand edit) is normalized on the way out. */
    @Test
    fun savedValuesAreNormalizedOnRead() {
        runBlocking {
            store.edit {
                it[doublePreferencesKey("floor_db")] = -200.0
                it[doublePreferencesKey("ceiling_db")] = 5.0
            }
        }
        assertEquals(VolumeLimits(-99.0, 0.0), open().limits.value)
    }

    /** A file with only one of the two values takes the other from the defaults. */
    @Test
    fun missingValueComesFromTheDefaults() {
        runBlocking { store.edit { it[doublePreferencesKey("ceiling_db")] = -40.0 } }
        assertEquals(VolumeLimits(DEFAULTS.floorDb, -40.0), open().limits.value)
    }

    /** A file that can't be read leaves the defaults in force, and says so. */
    @Test
    fun unreadableFileMeansDefaults() {
        val broken = object : DataStore<Preferences> {
            override val data: Flow<Preferences> = flow { throw IOException("disk") }

            override suspend fun updateData(transform: suspend (Preferences) -> Preferences) = error("not used")
        }
        val logs = mutableListOf<String>()
        val limits = open(broken, logs::add)
        assertEquals(DEFAULTS, limits.limits.value)
        assertEquals(LimitsProblem.UNREADABLE, limits.problem.value)
        assertTrue(logs.single().contains("disk"))
    }

    /** Opens the file in a store of its own and closes it again, as a process start and end would. */
    private fun <T> withStore(file: java.io.File, log: (String) -> Unit = {}, use: (LimitsStore) -> T): T {
        val own = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            return use(LimitsStore.create(file, own, ::fakeNormalize, { DEFAULTS }, log))
        } finally {
            runBlocking { own.coroutineContext[Job]!!.cancelAndJoin() }
        }
    }

    /** A damaged file is replaced by the defaults, logged, and the user is told to check the limits. */
    @Test
    fun damagedFileIsResetAndReported() {
        val file = dir.root.resolve("damaged.preferences_pb")
        file.writeBytes(ByteArray(64) { 0xFF.toByte() })
        val logs = mutableListOf<String>()
        withStore(file, logs::add) { limits ->
            assertEquals(DEFAULTS, limits.limits.value)
            assertEquals(LimitsProblem.RESET, limits.problem.value)
            // The replaced file takes new limits again.
            runBlocking { limits.set(VolumeLimits(-50.0, -30.0)) }
        }
        assertTrue(logs.single().contains("damaged"))
        assertEquals(VolumeLimits(-50.0, -30.0), withStore(file) { it.limits.value })
        assertEquals(null, withStore(file) { it.problem.value })
    }

    /**
     * The reset is remembered in the file: a process killed before the user
     * looked at the warning still shows it on the next start.
     */
    @Test
    fun resetIsReportedAgainAfterARestart() {
        val file = dir.root.resolve("damaged.preferences_pb")
        file.writeBytes(ByteArray(64) { 0xFF.toByte() })
        withStore(file) { assertEquals(LimitsProblem.RESET, it.problem.value) }
        withStore(file) {
            assertEquals(LimitsProblem.RESET, it.problem.value)
            assertEquals(DEFAULTS, it.limits.value)
        }
    }

    /** Dismissing the reset is remembered too, and keeps the defaults. */
    @Test
    fun acknowledgedResetIsNotReportedAgain() {
        val file = dir.root.resolve("damaged.preferences_pb")
        file.writeBytes(ByteArray(64) { 0xFF.toByte() })
        withStore(file) { runBlocking { it.acknowledge() } }
        withStore(file) {
            assertEquals(null, it.problem.value)
            assertEquals(DEFAULTS, it.limits.value)
        }
    }

    /** A save after a reset settles it for good. */
    @Test
    fun savedLimitsEndTheResetForGood() {
        val file = dir.root.resolve("damaged.preferences_pb")
        file.writeBytes(ByteArray(64) { 0xFF.toByte() })
        withStore(file) { runBlocking { it.set(VolumeLimits(-50.0, -30.0)) } }
        withStore(file) {
            assertEquals(null, it.problem.value)
            assertEquals(VolumeLimits(-50.0, -30.0), it.limits.value)
        }
    }

    /** A reset that can't be cleared on disk stays on screen, so it isn't lost. */
    @Test
    fun acknowledgeThatCannotBeSavedKeepsTheReset() {
        val flagged = object : DataStore<Preferences> {
            override val data: Flow<Preferences> = flowOf(
                androidx.datastore.preferences.core.preferencesOf(
                    androidx.datastore.preferences.core.booleanPreferencesKey("limits_reset") to true,
                ),
            )

            override suspend fun updateData(transform: suspend (Preferences) -> Preferences): Preferences =
                throw IOException("disk full")
        }
        val limits = open(flagged)
        assertEquals(LimitsProblem.RESET, limits.problem.value)
        assertThrows(IOException::class.java) { runBlocking { limits.acknowledge() } }
        assertEquals(LimitsProblem.RESET, limits.problem.value)
    }

    /**
     * Without the native library (an UnsatisfiedLinkError from the bridge)
     * the app still starts, with fixed limits and a problem to show; the
     * session then reports the library itself.
     */
    @Test
    fun missingNativeLibraryDoesNotCrashStartup() {
        val missing: (VolumeLimits) -> VolumeLimits = { throw UnsatisfiedLinkError("libtopctl_android.so") }
        val limits = LimitsStore.open(store, missing, { throw UnsatisfiedLinkError("libtopctl_android.so") })
        assertEquals(VolumeLimits(-60.0, -20.0), limits.limits.value)
        assertEquals(LimitsProblem.UNREADABLE, limits.problem.value)
        assertThrows(IOException::class.java) { runBlocking { limits.set(VolumeLimits(-50.0, -30.0)) } }
    }

    /** A good file, or none, is no problem. */
    @Test
    fun nothingToReportWhenTheFileIsFine() {
        val file = dir.root.resolve("fine.preferences_pb")
        assertEquals(null, withStore(file) { it.problem.value })
        withStore(file) { runBlocking { it.set(VolumeLimits(-50.0, -30.0)) } }
        assertEquals(null, withStore(file) { it.problem.value })
    }

    /** The defaults and the suggestion for a volume come from the bridge when it is there. */
    @Test
    fun defaultsAndSuggestionsComeFromTheBridge() {
        val limits = LimitsStore.open(store, ::fakeNormalize, { DEFAULTS }, firstRun = { VolumeLimits(it - 40.0, it) })
        assertEquals(DEFAULTS, limits.defaults)
        assertEquals(VolumeLimits(-75.0, -35.0), limits.suggestedFor(-35.0))
    }

    /** Without the native library the screen's own buttons still work, on fixed values, instead of crashing. */
    @Test
    fun missingNativeLibraryStillGivesDefaultsAndSuggestions() {
        val missing = { _: Double -> throw UnsatisfiedLinkError("libtopctl_android.so") }
        val limits = LimitsStore.open(store, ::fakeNormalize, { throw UnsatisfiedLinkError("x") }, firstRun = missing)
        assertEquals(VolumeLimits(-60.0, -20.0), limits.defaults)
        assertEquals(limits.defaults, limits.suggestedFor(-35.0))
        val working = LimitsStore.open(store, ::fakeNormalize, { DEFAULTS }, firstRun = missing)
        assertEquals(DEFAULTS, working.suggestedFor(-35.0))
    }

    /** A dismissal that can't be saved is logged, as well as thrown. */
    @Test
    fun failedAcknowledgeIsLogged() {
        val flagged = object : DataStore<Preferences> {
            override val data: Flow<Preferences> = flowOf(
                androidx.datastore.preferences.core.preferencesOf(
                    androidx.datastore.preferences.core.booleanPreferencesKey("limits_reset") to true,
                ),
            )

            override suspend fun updateData(transform: suspend (Preferences) -> Preferences): Preferences =
                throw IOException("disk full")
        }
        val logs = mutableListOf<String>()
        val limits = open(flagged, logs::add)
        assertThrows(IOException::class.java) { runBlocking { limits.acknowledge() } }
        assertTrue(logs.single().contains("disk full"))
    }

    /** Saving limits settles a problem, and so does the user dismissing it. */
    @Test
    fun savingOrAcknowledgingClearsTheProblem() {
        val broken = object : DataStore<Preferences> {
            override val data: Flow<Preferences> = flow { throw IOException("disk") }

            override suspend fun updateData(transform: suspend (Preferences) -> Preferences) = emptyPreferences()
        }
        val saved = open(broken)
        runBlocking { saved.set(VolumeLimits(-50.0, -30.0)) }
        assertEquals(null, saved.problem.value)
        val dismissed = open(broken)
        runBlocking { dismissed.acknowledge() }
        assertEquals(null, dismissed.problem.value)
    }

    /** A save that fails throws, and the limits in force stay what they were. */
    @Test
    fun failedSaveKeepsTheLimits() {
        val readOnly = object : DataStore<Preferences> {
            override val data: Flow<Preferences> = flowOf(emptyPreferences())

            override suspend fun updateData(transform: suspend (Preferences) -> Preferences): Preferences =
                throw IOException("disk full")
        }
        val limits = open(readOnly)
        assertThrows(IOException::class.java) { runBlocking { limits.set(VolumeLimits(-50.0, -30.0)) } }
        assertEquals(DEFAULTS, limits.limits.value)
    }
}
