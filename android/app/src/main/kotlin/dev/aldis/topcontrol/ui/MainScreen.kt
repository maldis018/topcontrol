package dev.aldis.topcontrol.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.session.SessionOwner
import dev.aldis.topcontrol.session.SessionView
import dev.aldis.topcontrol.settings.LimitsProblem

/** The everyday screen: status, volume, mute and standby, input, output and PEQ. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MainScreen(
    view: SessionView,
    limits: VolumeLimits,
    limitsProblem: LimitsProblem?,
    limitsProblemDismissFailed: Boolean,
    onDismissLimitsProblem: () -> Unit,
    session: SessionOwner,
    onOpenLimits: () -> Unit,
    onOpenAbout: () -> Unit,
) {
    val enabled = enabledFor(view)
    val snackbars = remember { SnackbarHostState() }

    // Each brief outcome is shown once. The count of the last one shown
    // survives a rotation; a fresh start begins at the current one, so an
    // outcome from before isn't announced again.
    var shownSeq by rememberSaveable { mutableLongStateOf(view.noteSeq) }
    val note = view.note
    val text = if (note != null && noteSpot(note) == NoteSpot.BRIEF && view.noteSeq != shownSeq) noteText(note) else null
    LaunchedEffect(view.noteSeq) {
        shownSeq = view.noteSeq
        if (text != null) {
            snackbars.currentSnackbarData?.dismiss()
            snackbars.showSnackbar(text)
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.app_name)) },
                actions = {
                    IconButton(onClick = onOpenLimits) {
                        Icon(Icons.Default.Settings, contentDescription = stringResource(R.string.limits_title))
                    }
                    IconButton(onClick = onOpenAbout) {
                        Icon(Icons.Default.Info, contentDescription = stringResource(R.string.about_title))
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbars) },
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            if (limitsProblem != null) {
                LimitsProblemCard(limitsProblem, limitsProblemDismissFailed, onCheck = onOpenLimits, onDismiss = onDismissLimitsProblem)
            }
            StatusCard(view, enabled, onConnect = session::connect)
            VolumeCard(
                view = view,
                limits = limits,
                enabled = enabled.volume,
                onSetVolume = session::setVolumeDb,
                onStep = session::volumeStep,
            )
            PowerRow(view, enabled, onMute = session::setMuted, onPower = session::setPower)
            val device = view.device
            if (device != null) {
                ChoiceGroup(
                    title = stringResource(R.string.input),
                    options = offeredInputs(device.input, device.masks.input),
                    selected = device.input,
                    label = { inputLabel(it) },
                    enabled = enabled.choices,
                    onSelect = session::setInput,
                )
                ChoiceGroup(
                    title = stringResource(R.string.output),
                    options = offeredOutputs(device.output, device.masks.output),
                    selected = device.output,
                    label = { outputLabel(it) },
                    enabled = enabled.choices,
                    onSelect = session::setOutput,
                )
                ChoiceGroup(
                    title = stringResource(R.string.peq),
                    options = peqPresets(device.peqPreset),
                    selected = device.peqPreset,
                    label = { peqLabel(it) },
                    enabled = enabled.choices,
                    onSelect = session::setPeqPreset,
                )
            }
        }
    }
}
