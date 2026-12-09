package dev.aldis.topcontrol

import android.app.Activity
import android.content.Intent
import android.hardware.usb.UsbManager
import android.os.Bundle
import android.widget.Button
import android.widget.TextView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import dev.aldis.topcontrol.session.Note
import dev.aldis.topcontrol.session.Phase
import dev.aldis.topcontrol.session.SessionView

/**
 * The phase A screen: connection state, firmware, volume, and one step down
 * or up. It only shows the session's state and forwards what the user does;
 * the session itself belongs to [TopControlApp].
 *
 * This is the app's one exported component, so it acts on nothing an
 * incoming intent carries (the safety grep enforces that): an attach intent
 * only asks the session to look for the DAC.
 */
class MainActivity : Activity() {
    private lateinit var app: TopControlApp
    private lateinit var phase: TextView
    private lateinit var firmware: TextView
    private lateinit var volume: TextView
    private lateinit var note: TextView
    private lateinit var down: Button
    private lateinit var up: Button
    private lateinit var connect: Button
    private var collecting: Job? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        app = application as TopControlApp
        setContentView(R.layout.activity_main)
        phase = findViewById(R.id.phase)
        firmware = findViewById(R.id.firmware)
        volume = findViewById(R.id.volume)
        note = findViewById(R.id.note)
        down = findViewById(R.id.volume_down)
        up = findViewById(R.id.volume_up)
        connect = findViewById(R.id.connect)
        down.setOnClickListener { app.session.volumeStep(-1) }
        up.setOnClickListener { app.session.volumeStep(+1) }
        connect.setOnClickListener { app.session.connect() }
        if (savedInstanceState == null) onAttachIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        onAttachIntent(intent)
    }

    override fun onStart() {
        super.onStart()
        collecting = CoroutineScope(Dispatchers.Main).launch { app.views.collect(::render) }
        app.session.setVisible(true)
    }

    override fun onStop() {
        app.session.setVisible(false)
        collecting?.cancel()
        super.onStop()
    }

    private fun onAttachIntent(intent: Intent?) {
        if (intent?.action == UsbManager.ACTION_USB_DEVICE_ATTACHED) app.session.connect()
    }

    private fun render(v: SessionView) {
        phase.setText(
            when (v.phase) {
                Phase.NO_DEVICE -> R.string.phase_no_device
                Phase.NEEDS_PERMISSION -> R.string.phase_needs_permission
                Phase.CONNECTING -> R.string.phase_connecting
                Phase.CONNECTED -> R.string.phase_connected
                Phase.DISCONNECTED -> R.string.phase_disconnected
            },
        )
        val d = v.device
        firmware.text = if (d == null) "" else getString(R.string.firmware, d.firmware)
        volume.text = when {
            d == null -> getString(R.string.no_value)
            !d.powered -> getString(R.string.standby)
            d.muted -> getString(R.string.volume_db_muted, d.volumeDb)
            else -> getString(R.string.volume_db, d.volumeDb)
        }
        val connected = v.phase == Phase.CONNECTED
        down.isEnabled = connected
        up.isEnabled = connected
        connect.isEnabled = v.phase == Phase.NEEDS_PERMISSION || v.phase == Phase.DISCONNECTED
        note.text = when (val n = v.note) {
            null -> ""
            is Note.Stepped ->
                if (n.outcome.sent) {
                    getString(R.string.note_stepped, n.outcome.volumeDb)
                } else {
                    getString(R.string.note_not_sent, n.outcome.volumeDb)
                }
            is Note.SettingApplied -> ""
            is Note.StepRefused -> getString(R.string.note_step_refused, n.reason)
            is Note.StepFailed -> getString(R.string.note_step_failed, n.reason)
            is Note.ConnectFailed -> getString(R.string.note_connect_failed, n.reason)
            is Note.Lost -> getString(R.string.note_lost, n.reason)
            Note.Unplugged -> getString(R.string.note_unplugged)
            Note.PermissionDenied -> getString(R.string.note_permission_denied)
            Note.ClosedWhenIdle -> getString(R.string.note_closed_when_idle)
        }
    }
}
