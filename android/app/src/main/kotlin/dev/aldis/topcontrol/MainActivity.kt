package dev.aldis.topcontrol

import android.content.Intent
import android.hardware.usb.UsbManager
import android.os.Bundle
import android.view.KeyEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import dev.aldis.topcontrol.ui.TopControlRoot
import dev.aldis.topcontrol.ui.TopControlTheme

/**
 * Hosts the Compose UI and tells the session when the app is on screen. The
 * session itself belongs to [TopControlApp].
 *
 * This is the app's one exported component, so it acts on nothing an
 * incoming intent carries (the safety grep enforces that): an attach intent
 * only asks the session to look for the DAC.
 */
class MainActivity : ComponentActivity() {
    private lateinit var app: TopControlApp

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        app = application as TopControlApp
        enableEdgeToEdge()
        setContent {
            TopControlTheme {
                TopControlRoot(app.session, app.limitsStore, app.views)
            }
        }
        if (savedInstanceState == null) onAttachIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        onAttachIntent(intent)
    }

    // Volume up and down go to the DAC while one is attached (KeysController
    // decides). onKeyDown and onKeyUp rather than dispatchKeyEvent, which
    // ComponentActivity restricts to androidx; the window's own volume
    // handling only runs when these return false.
    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean = app.keys.onKeyEvent(event) || super.onKeyDown(keyCode, event)

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean = app.keys.onKeyEvent(event) || super.onKeyUp(keyCode, event)

    override fun onStart() {
        super.onStart()
        app.session.setVisible(true)
    }

    override fun onStop() {
        app.session.setVisible(false)
        super.onStop()
    }

    private fun onAttachIntent(intent: Intent?) {
        if (intent?.action == UsbManager.ACTION_USB_DEVICE_ATTACHED) app.session.connect()
    }
}
