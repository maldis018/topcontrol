package dev.aldis.topcontrol.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.aldis.topcontrol.BuildConfig
import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.session.SessionView

private const val REPOSITORY_URL = "https://github.com/maldis018/topcontrol"

/**
 * About: the app and its version, the device and connection, the volume
 * keys (their live status and their help), then the license and the links.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun AboutScreen(view: SessionView, onBack: () -> Unit, onOpenLicenses: () -> Unit) {
    BackHandler(onBack = onBack)
    val uriHandler = LocalUriHandler.current
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.about_title)) },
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
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(stringResource(R.string.app_name), style = MaterialTheme.typography.headlineMedium)
                Text(
                    stringResource(R.string.about_version, BuildConfig.VERSION_NAME),
                    style = MaterialTheme.typography.titleSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(stringResource(R.string.about_tagline), style = MaterialTheme.typography.bodyLarge)
            }
            DeviceCard(view)
            KeysHelpSection()
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(stringResource(R.string.about_license), style = MaterialTheme.typography.bodyMedium)
                Text(stringResource(R.string.about_disclaimer), style = MaterialTheme.typography.bodyMedium)
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                FilledTonalButton(onClick = onOpenLicenses) { Text(stringResource(R.string.about_licenses_button)) }
                OutlinedButton(onClick = { uriHandler.openUri(REPOSITORY_URL) }) {
                    Text(stringResource(R.string.about_repository))
                }
            }
        }
    }
}

/** The connection as it is right now, and what the DAC says it is. */
@Composable
private fun DeviceCard(view: SessionView) {
    val status = statusOf(view)
    val device = view.device
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(stringResource(R.string.about_device_title), style = MaterialTheme.typography.titleMedium)
            Text(statusText(status), style = MaterialTheme.typography.bodyMedium)
            if (device != null) {
                Text(
                    stringResource(R.string.device_summary, device.deviceName, device.firmware),
                    style = MaterialTheme.typography.bodyMedium,
                )
            }
            if (status == Status.NO_DEVICE) {
                Text(stringResource(R.string.plug_in_hint), style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
}
