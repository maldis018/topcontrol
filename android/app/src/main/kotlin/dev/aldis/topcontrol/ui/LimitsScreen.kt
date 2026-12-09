package dev.aldis.topcontrol.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.RangeSlider
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.defaultLimits
import dev.aldis.topcontrol.ffi.firstRunLimits
import kotlinx.coroutines.launch
import java.io.IOException

/** What the last save did, for the line under the buttons. */
private sealed interface SaveResult {
    data class Saved(val limits: VolumeLimits, val how: LimitsSaved) : SaveResult

    data object Failed : SaveResult
}

/**
 * Edits the floor and ceiling. The sliders change a draft; Save stores it
 * (the store normalizes it) and the screen then shows what was stored.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LimitsScreen(
    saved: VolumeLimits,
    currentVolumeDb: Double?,
    onSave: suspend (VolumeLimits) -> VolumeLimits,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    var draft by remember { mutableStateOf(saved) }
    var result by remember { mutableStateOf<SaveResult?>(null) }
    val scope = rememberCoroutineScope()

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.limits_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
            )
        },
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(stringResource(R.string.limits_explanation), style = MaterialTheme.typography.bodyMedium)
            Text(stringResource(R.string.limits_ceiling_value, draft.ceilingDb), style = MaterialTheme.typography.titleMedium)
            Text(stringResource(R.string.limits_floor_value, draft.floorDb), style = MaterialTheme.typography.titleMedium)
            RangeSlider(
                value = draft.floorDb.toFloat()..draft.ceilingDb.toFloat(),
                onValueChange = { range ->
                    draft = VolumeLimits(snapToScale(range.start.toDouble()), snapToScale(range.endInclusive.toDouble()))
                    result = null
                },
                valueRange = MIN_VOLUME_DB.toFloat()..MAX_VOLUME_DB.toFloat(),
            )
            Button(
                onClick = {
                    scope.launch {
                        result = try {
                            val asked = draft
                            val stored = onSave(asked)
                            draft = stored
                            SaveResult.Saved(stored, limitsSavedAs(asked, stored))
                        } catch (e: IOException) {
                            SaveResult.Failed
                        }
                    }
                },
                enabled = draft != saved,
            ) { Text(stringResource(R.string.limits_save)) }
            OutlinedButton(
                onClick = {
                    // Only the ceiling: the floor stays as the user set it (saving
                    // keeps the two in order).
                    if (currentVolumeDb != null) {
                        draft = withCeilingOf(draft, firstRunLimits(currentVolumeDb))
                    }
                    result = null
                },
                enabled = currentVolumeDb != null,
            ) { Text(stringResource(R.string.limits_use_current)) }
            OutlinedButton(onClick = {
                draft = defaultLimits()
                result = null
            }) { Text(stringResource(R.string.limits_reset)) }
            when (val r = result) {
                is SaveResult.Saved -> Text(
                    stringResource(
                        if (r.how == LimitsSaved.AS_ASKED) R.string.limits_saved else R.string.limits_saved_adjusted,
                        r.limits.floorDb,
                        r.limits.ceilingDb,
                    ),
                )
                SaveResult.Failed -> Text(stringResource(R.string.limits_save_failed), color = MaterialTheme.colorScheme.error)
                null -> Unit
            }
        }
    }
}
