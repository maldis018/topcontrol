// AGP 9 compiles Kotlin itself (built-in Kotlin). Naming the Kotlin plugin
// here, unapplied, pins the Kotlin Gradle plugin AGP uses to the catalog's
// version instead of whatever AGP happens to depend on.
plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.kotlin.android) apply false
    alias(libs.plugins.kotlin.compose) apply false
    alias(libs.plugins.aboutlibraries) apply false
}
