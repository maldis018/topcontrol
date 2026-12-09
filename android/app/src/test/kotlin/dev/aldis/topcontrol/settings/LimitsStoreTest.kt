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
 * the ceiling.
 */
private fun fakeNormalize(l: VolumeLimits): VolumeLimits {
    val ceiling = l.ceilingDb.coerceIn(-98.0, 0.0)
    return VolumeLimits(l.floorDb.coerceIn(-99.0, ceiling - 1.0), ceiling)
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
    }

    /** A good file, or none, is no problem. */
    @Test
    fun nothingToReportWhenTheFileIsFine() {
        val file = dir.root.resolve("fine.preferences_pb")
        assertEquals(null, withStore(file) { it.problem.value })
        withStore(file) { runBlocking { it.set(VolumeLimits(-50.0, -30.0)) } }
        assertEquals(null, withStore(file) { it.problem.value })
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
        dismissed.acknowledge()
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
