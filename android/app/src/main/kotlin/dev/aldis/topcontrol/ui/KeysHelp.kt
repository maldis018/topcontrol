package dev.aldis.topcontrol.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.TopControlApp
import dev.aldis.topcontrol.keys.holdMessage

/**
 * The About screen's volume keys card. What the keys and the media-volume
 * hold are doing right now (the background status and the hold warning)
 * is always shown; how the keys work, the known gaps and gain staging are
 * behind their own headings.
 */
@Composable
fun KeysHelpSection() {
    val keys = (LocalContext.current.applicationContext as TopControlApp).keys
    val hold by keys.mediaVolume.collectAsState()
    val background by keys.backgroundKeys.collectAsState()
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(stringResource(R.string.keys_help_title), style = MaterialTheme.typography.titleMedium)
            Text(
                stringResource(if (background) R.string.keys_status_background_on else R.string.keys_status_background_off),
                style = MaterialTheme.typography.bodyMedium,
            )
            holdMessage(hold)?.let {
                Text(stringResource(it), color = LocalStatusColors.current.warning, style = MaterialTheme.typography.bodyMedium)
            }
            ExpandableSection(stringResource(R.string.keys_help_how_title), id = "keys-how") {
                Text(stringResource(R.string.keys_help_body), style = MaterialTheme.typography.bodyMedium)
            }
            ExpandableSection(stringResource(R.string.keys_help_gaps_title), id = "keys-gaps") {
                for (gap in GAPS) {
                    Text(stringResource(R.string.keys_help_gap_item, stringResource(gap)), style = MaterialTheme.typography.bodyMedium)
                }
            }
            ExpandableSection(stringResource(R.string.keys_gain_title), id = "keys-gain") {
                Text(stringResource(R.string.keys_gain_body), style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
}

private val GAPS = listOf(
    R.string.keys_help_gap_music_app,
    R.string.keys_help_gap_quick_settings,
    R.string.keys_help_gap_playing,
    R.string.keys_help_gap_media_volume,
    R.string.keys_help_gap_first_press,
)
