package dev.aldis.topcontrol.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.aldis.topcontrol.session.SessionOwner
import dev.aldis.topcontrol.session.SessionView
import dev.aldis.topcontrol.settings.LimitsStore
import kotlinx.coroutines.flow.StateFlow

private enum class Screen { MAIN, LIMITS, ABOUT }

/** The app's screens: the everyday controls, the limits editor and About. */
@Composable
fun TopControlRoot(session: SessionOwner, limitsStore: LimitsStore, views: StateFlow<SessionView>) {
    val view by views.collectAsStateWithLifecycle()
    val limits by limitsStore.limits.collectAsStateWithLifecycle()
    val limitsProblem by limitsStore.problem.collectAsStateWithLifecycle()
    var screen by rememberSaveable { mutableStateOf(Screen.MAIN) }
    when (screen) {
        Screen.MAIN -> MainScreen(
            view = view,
            limits = limits,
            limitsProblem = limitsProblem,
            onDismissLimitsProblem = limitsStore::acknowledge,
            session = session,
            onOpenLimits = { screen = Screen.LIMITS },
            onOpenAbout = { screen = Screen.ABOUT },
        )
        Screen.LIMITS -> LimitsScreen(
            saved = limits,
            currentVolumeDb = view.device?.volumeDb,
            onSave = { asked ->
                limitsStore.set(asked)
                limitsStore.limits.value
            },
            onBack = { screen = Screen.MAIN },
        )
        Screen.ABOUT -> AboutScreen(onBack = { screen = Screen.MAIN })
    }
}
