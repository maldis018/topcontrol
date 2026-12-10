package dev.aldis.topcontrol.settings

import androidx.datastore.core.DataStore
import androidx.datastore.core.handlers.ReplaceFileCorruptionHandler
import androidx.datastore.preferences.core.PreferenceDataStoreFactory
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.doublePreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.emptyPreferences
import androidx.datastore.preferences.core.preferencesOf
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.defaultLimits
import dev.aldis.topcontrol.ffi.firstRunLimits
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

/** Why the limits in force may not be the ones the user saved. */
enum class LimitsProblem {
    /**
     * The saved file was damaged and has been replaced: the defaults are in
     * force. Kept in the file itself, so it is reported on every start
     * until the user saves new limits or dismisses it.
     */
    RESET,

    /**
     * The saved limits couldn't be read (the file, or the native library
     * that normalizes them): the defaults are in force. Not kept; if the
     * file is still unreadable the next start reports it again.
     */
    UNREADABLE,
}

/**
 * The volume floor and ceiling the user chose, and their jump limit (on or
 * off, and its number), saved in DataStore. A file saved before the jump
 * limit existed reads with the default's (on, 6 dB).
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
 * to check them. A [LimitsProblem.RESET] stays, across restarts, until
 * [acknowledge] or a successful [set].
 */
class LimitsStore private constructor(
    private val store: DataStore<Preferences>,
    private val normalize: (VolumeLimits) -> VolumeLimits,
    initial: VolumeLimits,
    initialProblem: LimitsProblem?,
    /** The default limits, or fixed values if the native library can't be called. */
    val defaults: VolumeLimits,
    private val firstRun: (Double) -> VolumeLimits,
    private val log: (String) -> Unit,
) {
    private val current = MutableStateFlow(initial)
    val limits: StateFlow<VolumeLimits> = current.asStateFlow()

    private val trouble = MutableStateFlow(initialProblem)
    val problem: StateFlow<LimitsProblem?> = trouble.asStateFlow()

    /**
     * The limits to suggest when the DAC is at [volumeDb] (the ceiling at that
     * level, the floor well below), or [defaults] if the native library can't be called.
     */
    fun suggestedFor(volumeDb: Double): VolumeLimits = try {
        firstRun(volumeDb)
    } catch (e: LinkageError) {
        log("native library unavailable, suggesting the defaults: $e")
        defaults
    }

    // One save at a time, so the file and [limits] end up on the same value.
    private val saving = Mutex()

    /**
     * The user has seen the [problem]. A reset is cleared in the file too,
     * so it isn't reported again; if that fails this throws and the problem stays.
     */
    suspend fun acknowledge() {
        saving.withLock {
            try {
                store.edit { it.remove(RESET_FLAG) }
            } catch (e: IOException) {
                if (trouble.value == LimitsProblem.RESET) {
                    log("could not clear the limits reset warning: $e")
                    throw e
                }
            }
            trouble.value = null
        }
    }

    /**
     * Normalizes and saves [limits]. [limits] changes only once the
     * value is on disk; a failed write throws and leaves it as it was.
     */
    suspend fun set(limits: VolumeLimits) {
        val normalized = try {
            normalize(limits)
        } catch (e: LinkageError) {
            throw IOException("the native library that normalizes limits is not available", e)
        }
        saving.withLock {
            store.edit {
                it[FLOOR] = normalized.floorDb
                it[CEILING] = normalized.ceilingDb
                it[JUMP_LIMIT] = normalized.jumpLimit
                it[MAX_JUMP] = normalized.maxJumpDb
                it.remove(RESET_FLAG)
            }
            current.value = normalized
            trouble.value = null
        }
    }

    companion object {
        private val FLOOR = doublePreferencesKey("floor_db")
        private val CEILING = doublePreferencesKey("ceiling_db")
        private val JUMP_LIMIT = booleanPreferencesKey("jump_limit")
        private val MAX_JUMP = doublePreferencesKey("max_jump_db")

        // Written in place of a damaged file, so the reset is remembered.
        private val RESET_FLAG = booleanPreferencesKey("limits_reset")

        // Used only when the native library that owns the defaults can't be called.
        private val FALLBACK = VolumeLimits(floorDb = -60.0, ceilingDb = -20.0, jumpLimit = true, maxJumpDb = 6.0)

        /**
         * Opens the limits saved in [file]. A damaged file is replaced by
         * one holding only the reset flag (the [problem] is
         * [LimitsProblem.RESET]) rather than left to fail every later save.
         */
        fun create(
            file: File,
            scope: CoroutineScope,
            normalize: (VolumeLimits) -> VolumeLimits = ::normalizedLimits,
            defaults: () -> VolumeLimits = ::defaultLimits,
            log: (String) -> Unit = {},
            firstRun: (Double) -> VolumeLimits = ::firstRunLimits,
        ): LimitsStore {
            val store = PreferenceDataStoreFactory.create(
                corruptionHandler = ReplaceFileCorruptionHandler {
                    log("saved limits are damaged, replaced by the defaults: $it")
                    preferencesOf(RESET_FLAG to true)
                },
                scope = scope,
                produceFile = { file },
            )
            return open(store, normalize, defaults, log, firstRun)
        }

        /**
         * Opens the store, reading what is saved. A file that can't be read
         * counts as nothing saved (the default limits, [LimitsProblem.UNREADABLE]);
         * a value missing from a partly saved file is the default's. A file
         * holding the reset flag reports [LimitsProblem.RESET].
         *
         * A failure to call the native library (it normalizes and holds the
         * defaults) must not crash the application at launch, where the
         * session would report it on screen: the limits are then fixed
         * values and the problem is [LimitsProblem.UNREADABLE].
         */
        fun open(
            store: DataStore<Preferences>,
            normalize: (VolumeLimits) -> VolumeLimits = ::normalizedLimits,
            defaults: () -> VolumeLimits = ::defaultLimits,
            log: (String) -> Unit = {},
            firstRun: (Double) -> VolumeLimits = ::firstRunLimits,
        ): LimitsStore {
            var problem: LimitsProblem? = null
            val saved = try {
                runBlocking { store.data.first() }
            } catch (e: IOException) {
                log("limits file unreadable, using the defaults: $e")
                problem = LimitsProblem.UNREADABLE
                emptyPreferences()
            }
            if (problem == null && saved[RESET_FLAG] == true) problem = LimitsProblem.RESET
            var d = FALLBACK
            val initial = try {
                d = defaults()
                normalize(
                    VolumeLimits(
                        floorDb = saved[FLOOR] ?: d.floorDb,
                        ceilingDb = saved[CEILING] ?: d.ceilingDb,
                        jumpLimit = saved[JUMP_LIMIT] ?: d.jumpLimit,
                        maxJumpDb = saved[MAX_JUMP] ?: d.maxJumpDb,
                    ),
                )
            } catch (e: LinkageError) {
                log("native library unavailable, using fixed limits: $e")
                problem = LimitsProblem.UNREADABLE
                FALLBACK
            }
            return LimitsStore(store, normalize, initial, problem, d, firstRun, log)
        }
    }
}
