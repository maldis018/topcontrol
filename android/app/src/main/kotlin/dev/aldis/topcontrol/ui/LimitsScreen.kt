package dev.aldis.topcontrol.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RangeSlider
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.ffi.jumpLimitRangeDb
import kotlinx.coroutines.launch
import java.io.IOException

/** What the last save did, for the line under the buttons. */
private sealed interface SaveResult {
    data class Saved(val limits: VolumeLimits, val how: LimitsSaved) : SaveResult

    data object Failed : SaveResult
}

/** The jump limit's range from the bridge, or 1 to 30 dB if the native library can't be called. */
private fun jumpRange(): ClosedFloatingPointRange<Double> = try {
    val (min, max) = jumpLimitRangeDb()
    min..max
} catch (e: LinkageError) {
    1.0..30.0
}

/**
 * Edits the floor, the ceiling and the jump limit. The controls change a
 * draft; Save stores it (the store normalizes it) and the screen then shows
 * what was stored. Turning the jump limit off asks first: only "Turn off"
 * in the dialog changes the draft, and Save still has to store it.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LimitsScreen(
    saved: VolumeLimits,
    defaults: VolumeLimits,
    suggestedFor: (Double) -> VolumeLimits,
    currentVolumeDb: Double?,
    onSave: suspend (VolumeLimits) -> VolumeLimits,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    var draft by remember { mutableStateOf(saved) }
    var result by remember { mutableStateOf<SaveResult?>(null) }
    val jumpBounds = remember { jumpRange() }
    var jumpText by remember { mutableStateOf(jumpDbText(saved.maxJumpDb)) }
    var askOff by remember { mutableStateOf(false) }
    // Off keeps the number, so only a number that is in use has to be valid.
    val jumpValid = !draft.jumpLimit || parseJumpDb(jumpText, jumpBounds) != null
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
                    draft = draft.copy(
                    floorDb = snapToScale(range.start.toDouble()),
                    ceilingDb = snapToScale(range.endInclusive.toDouble()),
                )
                    result = null
                },
                valueRange = MIN_VOLUME_DB.toFloat()..MAX_VOLUME_DB.toFloat(),
            )
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Switch(
                    checked = draft.jumpLimit,
                    onCheckedChange = { on ->
                        if (on) draft = draft.copy(jumpLimit = true) else askOff = true
                        result = null
                    },
                )
                Text(stringResource(R.string.limits_jump_switch), style = MaterialTheme.typography.bodyLarge)
            }
            OutlinedTextField(
                value = jumpText,
                onValueChange = { text ->
                    jumpText = text
                    parseJumpDb(text, jumpBounds)?.let { draft = draft.copy(maxJumpDb = it) }
                    result = null
                },
                modifier = Modifier.width(200.dp),
                enabled = draft.jumpLimit,
                singleLine = true,
                label = { Text(stringResource(R.string.limits_jump_field)) },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                isError = !jumpValid,
                supportingText = if (jumpValid) {
                    null
                } else {
                    { Text(stringResource(R.string.limits_jump_invalid, jumpBounds.start, jumpBounds.endInclusive)) }
                },
            )
            if (!draft.jumpLimit) {
                Text(
                    stringResource(R.string.limits_jump_off),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            Text(stringResource(R.string.limits_jump_explanation), style = MaterialTheme.typography.bodySmall)
            Button(
                onClick = {
                    scope.launch {
                        result = try {
                            val asked = draft
                            val stored = onSave(asked)
                            draft = stored
                            jumpText = jumpDbText(stored.maxJumpDb)
                            SaveResult.Saved(stored, limitsSavedAs(asked, stored))
                        } catch (e: IOException) {
                            SaveResult.Failed
                        }
                    }
                },
                enabled = draft != saved && jumpValid,
            ) { Text(stringResource(R.string.limits_save)) }
            OutlinedButton(
                onClick = {
                    // The ceiling only, unless the floor would end up too close to it.
                    if (currentVolumeDb != null) draft = withCeilingOf(draft, suggestedFor(currentVolumeDb))
                    result = null
                },
                enabled = currentVolumeDb != null,
            ) { Text(stringResource(R.string.limits_use_current)) }
            OutlinedButton(onClick = {
                draft = defaults
                jumpText = jumpDbText(defaults.maxJumpDb)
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
    if (askOff) {
        // Cancel is the safe choice: the back gesture and a tap outside cancel too.
        AlertDialog(
            onDismissRequest = { askOff = false },
            // Decorative: the title says the same thing.
            icon = { Icon(Icons.Filled.Warning, contentDescription = null, tint = MaterialTheme.colorScheme.error) },
            title = { Text(stringResource(R.string.limits_jump_dialog_title)) },
            text = { Text(stringResource(R.string.limits_jump_dialog_text)) },
            confirmButton = {
                TextButton(onClick = {
                    draft = draft.copy(jumpLimit = false)
                    askOff = false
                }) { Text(stringResource(R.string.limits_jump_dialog_confirm)) }
            },
            dismissButton = {
                TextButton(onClick = { askOff = false }) { Text(stringResource(R.string.limits_jump_dialog_cancel)) }
            },
        )
    }
}
