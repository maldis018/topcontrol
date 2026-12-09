package dev.aldis.topcontrol.settings

import androidx.datastore.core.DataStore
import androidx.datastore.core.handlers.ReplaceFileCorruptionHandler
import androidx.datastore.preferences.core.PreferenceDataStoreFactory
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.doublePreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.emptyPreferences
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.defaultLimits
import dev.aldis.topcontrol.ffi.normalizedLimits
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.io.File
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean

/** Why the limits in force may not be the ones the user saved. */
enum class LimitsProblem {
    /** The saved file was damaged and has been replaced: the defaults are in force. */
    RESET,

    /** The saved file couldn't be read: the defaults are in force, and the file is as it was. */
    UNREADABLE,
}

/**
 * The volume floor and ceiling the user chose, saved in DataStore.
 *
 * [limits] is always normalized (snapped onto the DAC's scale and kept in
 * order, by the bridge's `normalizedLimits`) and holds the saved value from
 * the first read: [open] reads the file before returning, because the
 * session reads [limits] on every volume write and a stale default ceiling
 * in the first moments could let a key press go louder than the user allows.
 * When nothing is saved, [limits] is the default.
 *
 * The default ceiling is louder than a user may have chosen, so when saved
 * limits can't be used, [problem] says so, for the screen to tell the user
 * to check them. It stays until [acknowledge] or a successful [set].
 */
class LimitsStore private constructor(
    private val store: DataStore<Preferences>,
    private val normalize: (VolumeLimits) -> VolumeLimits,
    initial: VolumeLimits,
    initialProblem: LimitsProblem?,
) {
    private val current = MutableStateFlow(initial)
    val limits: StateFlow<VolumeLimits> = current.asStateFlow()

    private val trouble = MutableStateFlow(initialProblem)
    val problem: StateFlow<LimitsProblem?> = trouble.asStateFlow()

    /** The user has seen the [problem]. */
    fun acknowledge() {
        trouble.value = null
    }

    // One save at a time, so the file and [limits] end up on the same value.
    private val saving = Mutex()

    /**
     * Normalizes and saves [limits]. [limits] changes only once the
     * value is on disk; a failed write throws and leaves it as it was.
     */
    suspend fun set(limits: VolumeLimits) {
        val normalized = normalize(limits)
        saving.withLock {
            store.edit {
                it[FLOOR] = normalized.floorDb
                it[CEILING] = normalized.ceilingDb
            }
            current.value = normalized
            trouble.value = null
        }
    }

    companion object {
        private val FLOOR = doublePreferencesKey("floor_db")
        private val CEILING = doublePreferencesKey("ceiling_db")

        /**
         * Opens the limits saved in [file]. A damaged file is replaced
         * (the [problem] is [LimitsProblem.RESET]) rather than left to fail
         * every later save.
         */
        fun create(
            file: File,
            scope: CoroutineScope,
            normalize: (VolumeLimits) -> VolumeLimits = ::normalizedLimits,
            defaults: () -> VolumeLimits = ::defaultLimits,
            log: (String) -> Unit = {},
        ): LimitsStore {
            val replaced = AtomicBoolean(false)
            val store = PreferenceDataStoreFactory.create(
                corruptionHandler = ReplaceFileCorruptionHandler {
                    log("saved limits are damaged, replaced by the defaults: $it")
                    replaced.set(true)
                    emptyPreferences()
                },
                scope = scope,
                produceFile = { file },
            )
            return open(store, normalize, defaults, log, wasReplaced = replaced::get)
        }

        /**
         * Opens the store, reading what is saved. A file that can't be read
         * counts as nothing saved (the default limits, [LimitsProblem.UNREADABLE]);
         * a value missing from a partly saved file is the default's.
         * [wasReplaced] says the file was found damaged and replaced while reading.
         */
        fun open(
            store: DataStore<Preferences>,
            normalize: (VolumeLimits) -> VolumeLimits = ::normalizedLimits,
            defaults: () -> VolumeLimits = ::defaultLimits,
            log: (String) -> Unit = {},
            wasReplaced: () -> Boolean = { false },
        ): LimitsStore {
            var problem: LimitsProblem? = null
            val saved = try {
                runBlocking { store.data.first() }
            } catch (e: IOException) {
                log("limits file unreadable, using the defaults: $e")
                problem = LimitsProblem.UNREADABLE
                emptyPreferences()
            }
            if (problem == null && wasReplaced()) problem = LimitsProblem.RESET
            val d = defaults()
            val read = VolumeLimits(saved[FLOOR] ?: d.floorDb, saved[CEILING] ?: d.ceilingDb)
            return LimitsStore(store, normalize, normalize(read), problem)
        }
    }
}
