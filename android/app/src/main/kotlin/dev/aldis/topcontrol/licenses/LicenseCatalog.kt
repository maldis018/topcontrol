package dev.aldis.topcontrol.licenses

import android.content.Context
import dev.aldis.topcontrol.BuildConfig
import dev.aldis.topcontrol.R
import java.io.IOException

/** Everything the licenses screen lists, in the order it shows it. */
data class LicenseCatalog(
    val app: Component,
    val android: List<Component>,
    val rust: List<Component>,
) {
    fun find(key: String): Component? = (listOf(app) + android + rust).firstOrNull { it.key == key }

    companion object {
        /** The assets the build generates (see app/build.gradle.kts). */
        private const val RUST_ASSET = "licenses-rust.txt"
        private const val MIT_ASSET = "LICENSE-MIT"
        private const val APACHE_ASSET = "LICENSE-APACHE"

        /** Top Control itself, under either of its two licenses. */
        fun appComponent(version: String, mit: String, apache: String) = Component(
            origin = Origin.PROJECT,
            id = "topcontrol",
            title = "Top Control",
            version = version,
            licenseLabel = "MIT OR Apache-2.0",
            texts = listOf(
                LicenseText("MIT License", mit.trim()),
                LicenseText("Apache License 2.0", apache.trim()),
            ).onEach { if (it.text.isEmpty()) throw LicenseDataException("the ${it.name} text of Top Control is empty") },
        )

        /** Reads the generated files out of the APK; throws if any is missing or damaged. */
        @Throws(IOException::class, LicenseDataException::class)
        fun load(context: Context): LicenseCatalog {
            fun asset(name: String) = context.assets.open(name).use { it.readBytes().toString(Charsets.UTF_8) }
            val android = context.resources.openRawResource(R.raw.aboutlibraries).use { it.readBytes().toString(Charsets.UTF_8) }
            return LicenseCatalog(
                app = appComponent(BuildConfig.VERSION_NAME, asset(MIT_ASSET), asset(APACHE_ASSET)),
                android = AndroidLicenseList.parse(android),
                rust = RustLicenseList.parse(asset(RUST_ASSET)),
            )
        }
    }
}
