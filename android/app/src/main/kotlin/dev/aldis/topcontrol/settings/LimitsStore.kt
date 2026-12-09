package dev.aldis.topcontrol.settings

import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.doublePreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.emptyPreferences
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.defaultLimits
import dev.aldis.topcontrol.ffi.normalizedLimits
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.io.IOException

/**
 * The volume floor and ceiling the user chose, saved in DataStore.
 *
 * [limits] is always normalized (snapped onto the DAC's scale and kept in
 * order, by the bridge's `normalizedLimits`) and holds the saved value from
 * the first read: [open] reads the file before returning, because the
 * session reads [limits] on every volume write and a stale default ceiling
 * in the first moments could let a key press go louder than the user allows.
 * When nothing is saved, [limits] is the default.
 */
class LimitsStore private constructor(
    private val store: DataStore<Preferences>,
    private val normalize: (VolumeLimits) -> VolumeLimits,
    initial: VolumeLimits,
) {
    private val current = MutableStateFlow(initial)
    val limits: StateFlow<VolumeLimits> = current.asStateFlow()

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
        }
    }

    companion object {
        private val FLOOR = doublePreferencesKey("floor_db")
        private val CEILING = doublePreferencesKey("ceiling_db")

        /**
         * Opens the store, reading what is saved. A file that can't be read
         * counts as nothing saved (the default limits); a value missing from
         * a partly saved file is the default's.
         */
        fun open(
            store: DataStore<Preferences>,
            normalize: (VolumeLimits) -> VolumeLimits = ::normalizedLimits,
            defaults: () -> VolumeLimits = ::defaultLimits,
            log: (String) -> Unit = {},
        ): LimitsStore {
            val saved = try {
                runBlocking { store.data.first() }
            } catch (e: IOException) {
                log("limits file unreadable, using the defaults: $e")
                emptyPreferences()
            }
            val d = defaults()
            val read = VolumeLimits(saved[FLOOR] ?: d.floorDb, saved[CEILING] ?: d.ceilingDb)
            return LimitsStore(store, normalize, normalize(read))
        }
    }
}
