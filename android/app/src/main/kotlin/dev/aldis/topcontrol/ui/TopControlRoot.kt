package dev.aldis.topcontrol.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.aldis.topcontrol.session.SessionOwner
import dev.aldis.topcontrol.session.SessionView
import dev.aldis.topcontrol.settings.LimitsStore
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import java.io.IOException

private enum class Screen { MAIN, LIMITS, ABOUT, LICENSES }

/** The app's screens: the everyday controls, the limits editor, About and its open-source licenses. */
@Composable
fun TopControlRoot(session: SessionOwner, limitsStore: LimitsStore, views: StateFlow<SessionView>) {
    val view by views.collectAsStateWithLifecycle()
    val limits by limitsStore.limits.collectAsStateWithLifecycle()
    val limitsProblem by limitsStore.problem.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    var dismissFailed by remember { mutableStateOf(false) }
    var screen by rememberSaveable { mutableStateOf(Screen.MAIN) }
    when (screen) {
        Screen.MAIN -> MainScreen(
            view = view,
            limits = limits,
            limitsProblem = limitsProblem,
            limitsProblemDismissFailed = dismissFailed,
            onDismissLimitsProblem = {
                scope.launch {
                    dismissFailed = try {
                        limitsStore.acknowledge()
                        false
                    } catch (e: IOException) {
                        true // The store logged it; the card says so and can be tried again.
                    }
                }
            },
            session = session,
            onOpenLimits = { screen = Screen.LIMITS },
            onOpenAbout = { screen = Screen.ABOUT },
        )
        Screen.LIMITS -> LimitsScreen(
            saved = limits,
            defaults = limitsStore.defaults,
            suggestedFor = limitsStore::suggestedFor,
            currentVolumeDb = view.device?.volumeDb,
            onSave = { asked ->
                limitsStore.set(asked)
                limitsStore.limits.value
            },
            onBack = { screen = Screen.MAIN },
        )
        Screen.ABOUT -> AboutScreen(
            view = view,
            onBack = { screen = Screen.MAIN },
            onOpenLicenses = { screen = Screen.LICENSES },
        )
        Screen.LICENSES -> LicensesScreen(onBack = { screen = Screen.ABOUT })
    }
}
