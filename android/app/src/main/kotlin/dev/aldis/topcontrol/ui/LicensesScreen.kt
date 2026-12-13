package dev.aldis.topcontrol.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import dev.aldis.topcontrol.R
import dev.aldis.topcontrol.licenses.Component
import dev.aldis.topcontrol.licenses.LicenseCatalog
import dev.aldis.topcontrol.licenses.LicenseDataException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.IOException

private sealed interface Loaded {
    data object Loading : Loaded

    data class Ready(val catalog: LicenseCatalog) : Loaded

    data class Failed(val reason: String) : Loaded
}

/**
 * The open-source licenses: Top Control's own, the Android libraries and
 * the Rust crates in the app, each with its full license text. All of it is
 * generated into the APK at build time, so it needs no connection. A tap on
 * a component opens its texts; Back goes from the texts to the list to About.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LicensesScreen(onBack: () -> Unit) {
    val context = LocalContext.current
    val loaded by produceState<Loaded>(Loaded.Loading, context) {
        value = withContext(Dispatchers.IO) {
            try {
                Loaded.Ready(LicenseCatalog.load(context))
            } catch (e: IOException) {
                Loaded.Failed(e.message ?: e.javaClass.simpleName)
            } catch (e: LicenseDataException) {
                Loaded.Failed(e.message ?: e.javaClass.simpleName)
            }
        }
    }
    var selectedKey by rememberSaveable { mutableStateOf<String?>(null) }
    val catalog = (loaded as? Loaded.Ready)?.catalog
    val selected = selectedKey?.let { catalog?.find(it) }
    val back = { if (selected != null) selectedKey = null else onBack() }
    BackHandler(onBack = back)
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(selected?.title ?: stringResource(R.string.licenses_title)) },
                navigationIcon = {
                    IconButton(onClick = back) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
            )
        },
    ) { padding ->
        Box(Modifier.fillMaxSize().padding(padding)) {
            when (val state = loaded) {
                Loaded.Loading -> CircularProgressIndicator(Modifier.align(Alignment.Center))
                is Loaded.Failed -> Text(
                    stringResource(R.string.licenses_load_failed, state.reason),
                    Modifier.padding(16.dp),
                    color = MaterialTheme.colorScheme.error,
                )
                is Loaded.Ready ->
                    if (selected != null) LicenseTexts(selected) else LicenseList(state.catalog) { selectedKey = it.key }
            }
        }
    }
}

@Composable
private fun LicenseList(catalog: LicenseCatalog, onOpen: (Component) -> Unit) {
    LazyColumn(Modifier.fillMaxSize()) {
        item {
            Text(
                stringResource(R.string.licenses_intro),
                Modifier.padding(16.dp),
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        item { SectionHeader(stringResource(R.string.licenses_section_app)) }
        item { ComponentRow(catalog.app, onOpen) }
        item { SectionHeader(stringResource(R.string.licenses_section_android, catalog.android.size)) }
        items(catalog.android, key = { it.key }) { ComponentRow(it, onOpen) }
        item { SectionHeader(stringResource(R.string.licenses_section_rust, catalog.rust.size)) }
        items(catalog.rust, key = { it.key }) { ComponentRow(it, onOpen) }
    }
}

@Composable
private fun SectionHeader(text: String) {
    Column(Modifier.fillMaxWidth().padding(top = 8.dp)) {
        HorizontalDivider()
        Text(
            text,
            Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.primary,
        )
    }
}

@Composable
private fun ComponentRow(component: Component, onOpen: (Component) -> Unit) {
    ListItem(
        headlineContent = { Text(component.title) },
        supportingContent = {
            Text(stringResource(R.string.licenses_item_summary, component.version, component.licenseLabel))
        },
        modifier = Modifier.clickable { onOpen(component) },
    )
}

@Composable
private fun LicenseTexts(component: Component) {
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (component.id != component.title) Text(component.id, style = MaterialTheme.typography.bodyMedium)
            if (component.version.isNotEmpty()) {
                Text(stringResource(R.string.licenses_version, component.version), style = MaterialTheme.typography.bodyMedium)
            }
            Text(stringResource(R.string.licenses_license_label, component.licenseLabel), style = MaterialTheme.typography.bodyMedium)
        }
        for (license in component.texts) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(license.name, style = MaterialTheme.typography.titleSmall)
                Surface(color = MaterialTheme.colorScheme.surfaceVariant, shape = MaterialTheme.shapes.small) {
                    SelectionContainer {
                        Text(
                            license.text,
                            Modifier.padding(12.dp),
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = FontFamily.Monospace,
                        )
                    }
                }
            }
        }
    }
}
