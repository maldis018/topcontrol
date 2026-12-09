package dev.aldis.topcontrol.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.ffi.VolumeLimits
import dev.aldis.topcontrol.session.SessionView
import kotlinx.coroutines.delay

private const val MIN_DB = MIN_VOLUME_DB.toFloat()
private const val MAX_DB = MAX_VOLUME_DB.toFloat()
private val ThumbSize = 24.dp
private const val PENDING_TIMEOUT_MS = 3_000L

/**
 * The volume: a large readout, a slider over the DAC's whole range with the
 * floor and ceiling marked, and step buttons. The readout turns to the
 * warning color when the level is outside the markers. Dragging only moves
 * the thumb; one request goes out on release, and the bridge holds it to
 * the ceiling and the jump limit.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun VolumeCard(
    view: SessionView,
    limits: VolumeLimits,
    enabled: Boolean,
    onSetVolume: (Double) -> Unit,
    onStep: (Int) -> Unit,
) {
    var dragging by remember { mutableStateOf<Double?>(null) }
    var pending by remember { mutableStateOf<PendingVolume?>(null) }
    // The count of answers in [shownVolume] assumes each request gets its own
    // note. If the session ever answers several requests with one, the
    // request would stay on screen in place of the DAC's level, so it also
    // times out.
    LaunchedEffect(pending) {
        if (pending != null) {
            delay(PENDING_TIMEOUT_MS)
            pending = null
        }
    }
    val readout = volumeReadout(view, limits, dragging ?: shownVolume(pending, view.noteSeq))
    val warning = LocalStatusColors.current.warning
    val numberColor = if (readout.outside) warning else MaterialTheme.colorScheme.onSurface
    val db = readout.db

    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                text = if (db == null) stringResource(R.string.no_value) else stringResource(R.string.volume_db, db),
                color = if (db == null) MaterialTheme.colorScheme.outline else numberColor,
                fontSize = 44.sp,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = hintText(readout.hint),
                color = if (readout.hintIsWarning) warning else MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodyMedium,
            )
            val sliderContentDescription = stringResource(R.string.volume_slider)
            Slider(
                value = (db ?: MIN_DB.toDouble()).toFloat(),
                onValueChange = { dragging = snapToScale(it.toDouble()) },
                onValueChangeFinished = {
                    dragging?.let {
                        pending = requestVolume(pending, it, view.noteSeq)
                        onSetVolume(it)
                    }
                    dragging = null
                },
                enabled = enabled,
                valueRange = MIN_DB..MAX_DB,
                thumb = {
                    Box(
                        Modifier
                            .size(ThumbSize)
                            .background(if (!enabled) MaterialTheme.colorScheme.outline else if (readout.outside) warning else MaterialTheme.colorScheme.primary, CircleShape),
                    )
                },
                track = { LimitsTrack(it.value, limits, enabled, readout.outside) },
                modifier = Modifier.semantics { contentDescription = sliderContentDescription },
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(stringResource(R.string.floor_marker, limits.floorDb), style = MaterialTheme.typography.labelMedium)
                Text(stringResource(R.string.ceiling_marker, limits.ceilingDb), style = MaterialTheme.typography.labelMedium)
            }
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterHorizontally),
            ) {
                val down = stringResource(R.string.volume_down)
                val up = stringResource(R.string.volume_up)
                FilledTonalButton(
                    onClick = { onStep(-1) },
                    enabled = enabled,
                    modifier = Modifier.semantics { contentDescription = down },
                ) { Text(stringResource(R.string.step_down_symbol), fontSize = 20.sp) }
                FilledTonalButton(
                    onClick = { onStep(+1) },
                    enabled = enabled,
                    modifier = Modifier.semantics { contentDescription = up },
                ) { Text(stringResource(R.string.step_up_symbol), fontSize = 20.sp) }
            }
        }
    }
}

@Composable
private fun hintText(hint: VolumeHint): String = when (hint) {
    VolumeHint.NONE -> ""
    VolumeHint.NOT_CONNECTED -> stringResource(R.string.hint_not_connected)
    VolumeHint.STANDBY -> stringResource(R.string.hint_standby)
    VolumeHint.MUTED -> stringResource(R.string.hint_muted)
    VolumeHint.OUTSIDE_LIMITS -> stringResource(R.string.hint_outside_limits)
    VolumeHint.FIXED_LEVEL -> stringResource(R.string.hint_fixed_level)
}

/**
 * The slider's track: the whole range faintly, the band between the floor
 * and the ceiling stronger, a tick at each marker, and the part up to the
 * thumb filled.
 */
@Composable
private fun LimitsTrack(valueDb: Float, limits: VolumeLimits, enabled: Boolean, outside: Boolean) {
    val colors = MaterialTheme.colorScheme
    val base = colors.surfaceVariant
    val band = colors.outlineVariant
    val fill = if (!enabled) colors.outline else if (outside) LocalStatusColors.current.warning else colors.primary
    val tick = colors.onSurface
    Canvas(
        Modifier
            .fillMaxWidth()
            .height(ThumbSize),
    ) {
        // The thumb's center travels from half a thumb in to half a thumb in.
        val inset = ThumbSize.toPx() / 2
        val usable = size.width - 2 * inset
        fun x(db: Float) = inset + usable * ((db - MIN_DB) / (MAX_DB - MIN_DB)).coerceIn(0f, 1f)
        val y = size.height / 2
        fun line(from: Float, to: Float, color: Color, width: Float) =
            drawLine(color, Offset(from, y), Offset(to, y), strokeWidth = width, cap = StrokeCap.Round)
        line(x(MIN_DB), x(MAX_DB), base, 4.dp.toPx())
        line(x(limits.floorDb.toFloat()), x(limits.ceilingDb.toFloat()), band, 8.dp.toPx())
        line(x(MIN_DB), x(valueDb), fill, 4.dp.toPx())
        for (marker in listOf(limits.floorDb, limits.ceilingDb)) {
            val mx = x(marker.toFloat())
            drawLine(tick, Offset(mx, y - 9.dp.toPx()), Offset(mx, y + 9.dp.toPx()), strokeWidth = 2.dp.toPx())
        }
    }
}
