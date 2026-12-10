package dev.aldis.topcontrol.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.background
import androidx.compose.material3.Button
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.Card
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.ffi.DeviceState
import dev.aldis.topcontrol.session.SessionView
import dev.aldis.topcontrol.settings.LimitsProblem

/** The connection state, what the DAC is, why a session ended, and Connect. */
@Composable
fun StatusCard(view: SessionView, enabled: Enabled, onConnect: () -> Unit) {
    val status = statusOf(view)
    val colors = LocalStatusColors.current
    val dot = when (status) {
        Status.CONNECTED -> colors.ok
        Status.STANDBY, Status.CONNECTING -> colors.warning
        Status.NEEDS_PERMISSION, Status.DISCONNECTED -> MaterialTheme.colorScheme.error
        Status.NO_DEVICE -> MaterialTheme.colorScheme.outline
    }
    val device: DeviceState? = view.device
    val note = view.note?.takeIf { noteSpot(it) == NoteSpot.STATUS }?.let { noteText(it) }
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Box(Modifier.size(12.dp).background(dot, CircleShape))
                Text(statusText(status), style = MaterialTheme.typography.titleMedium)
            }
            if (device != null) {
                Text(
                    stringResource(R.string.device_summary, device.deviceName, device.firmware),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (device.sampleRateHz != null) {
                    Text(
                        stringResource(R.string.sample_rate, device.sampleRate),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (note != null) Text(note, style = MaterialTheme.typography.bodyMedium)
            if (status == Status.NO_DEVICE) {
                Text(stringResource(R.string.plug_in_hint), style = MaterialTheme.typography.bodyMedium)
            }
            if (enabled.connect) Button(onClick = onConnect) { Text(stringResource(R.string.connect)) }
        }
    }
}

@Composable
internal fun statusText(status: Status): String = stringResource(
    when (status) {
        Status.NO_DEVICE -> R.string.status_no_device
        Status.NEEDS_PERMISSION -> R.string.status_needs_permission
        Status.CONNECTING -> R.string.status_connecting
        Status.CONNECTED -> R.string.status_connected
        Status.STANDBY -> R.string.status_standby
        Status.DISCONNECTED -> R.string.status_disconnected
    },
)

/**
 * Tells the user the saved volume limits couldn't be used, so the defaults
 * (whose ceiling may be louder than the user chose) are in force.
 */
@Composable
fun LimitsProblemCard(problem: LimitsProblem, dismissFailed: Boolean, onCheck: () -> Unit, onDismiss: () -> Unit) {
    Card(Modifier.fillMaxWidth(), colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                stringResource(
                    if (problem == LimitsProblem.RESET) R.string.limits_problem_reset else R.string.limits_problem_unreadable,
                ),
                color = MaterialTheme.colorScheme.onErrorContainer,
            )
            if (dismissFailed) {
                Text(stringResource(R.string.limits_problem_dismiss_failed), color = MaterialTheme.colorScheme.onErrorContainer)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(onClick = onCheck) { Text(stringResource(R.string.limits_problem_check)) }
                OutlinedButton(onClick = onDismiss) { Text(stringResource(R.string.limits_problem_dismiss)) }
            }
        }
    }
}

/** Mute and standby, as buttons that name what a tap does next. */
@Composable
fun PowerRow(view: SessionView, enabled: Enabled, onMute: (Boolean) -> Unit, onPower: (Boolean) -> Unit) {
    val muted = view.device?.muted == true
    val powered = view.device?.powered != false
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        if (muted) {
            Button(onClick = { onMute(false) }, enabled = enabled.mute) { Text(stringResource(R.string.unmute)) }
        } else {
            FilledTonalButton(onClick = { onMute(true) }, enabled = enabled.mute) { Text(stringResource(R.string.mute)) }
        }
        OutlinedButton(onClick = { onPower(!powered) }, enabled = enabled.power) {
            Text(stringResource(if (powered) R.string.standby else R.string.wake))
        }
    }
}

/** One setting's options as chips; the DAC's current choice is selected. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun <T> ChoiceGroup(
    title: String,
    options: List<T>,
    selected: T?,
    label: @Composable (T) -> String,
    enabled: Boolean,
    onSelect: (T) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(title, style = MaterialTheme.typography.titleSmall)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (option in options) {
                FilterChip(
                    selected = option == selected,
                    onClick = { onSelect(option) },
                    enabled = enabled,
                    label = { Text(label(option)) },
                )
            }
        }
    }
}
