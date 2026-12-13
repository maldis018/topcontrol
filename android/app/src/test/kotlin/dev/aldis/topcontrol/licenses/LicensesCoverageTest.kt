package dev.aldis.topcontrol.licenses

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * Checks the license lists the build generated against the dependency graphs
 * they were generated from, so a crate or library can't go missing from what
 * the app shows. Gradle points the test at the files (see app/build.gradle.kts);
 * run outside Gradle, they are missing and every test here fails.
 */
class LicensesCoverageTest {
    private fun file(property: String): File {
        val path = System.getProperty(property) ?: error("$property is not set: run these tests through Gradle")
        return File(path).also { assertTrue("$path does not exist", it.exists()) }
    }

    private val rust by lazy { RustLicenseList.parse(file("topctl.licenses.rust").readText()) }
    private val android by lazy { AndroidLicenseList.parse(file("topctl.licenses.android").readText()) }

    /** Every crate cargo says libtopctl_android.so is built from has a license text, and nothing else is listed. */
    @Test
    fun everyRustCrateIsListed() {
        val built = file("topctl.licenses.rustCrates").readLines().filter { it.isNotBlank() }.toSet()
        val listed = rust.map { "${it.id} ${it.version}" }.toSet()
        assertTrue("no crates in cargo's tree", built.size > 50)
        assertEquals("crates missing from the license list", emptySet<String>(), built - listed)
        assertEquals("crates listed that the build doesn't use", emptySet<String>(), listed - built)
    }

    /** Every module in the release runtime classpath is in the Android license list at the same version. */
    @Test
    fun everyRuntimeLibraryIsListed() {
        val modules = file("topctl.licenses.androidModules").readLines().filter { it.isNotBlank() }
        assertTrue("no modules in the classpath", modules.size > 50)
        val listed = android.associate { it.id to it.version }
        // Kotlin Multiplatform libraries resolve to a platform artifact (ui-android, okio-jvm); the list names the root.
        fun root(artifact: String) = artifact.removeSuffix("-android").removeSuffix("-jvm")
        val listedRoots = listed.mapKeys { (id, _) -> id.substringBefore(":") + ":" + root(id.substringAfter(":")) }
        val missing = modules.filter { module ->
            val (group, artifact, version) = module.split(":")
            listedRoots["$group:${root(artifact)}"] != version
        }
        assertEquals("classpath modules missing from the license list (or at another version)", emptyList<String>(), missing)
    }

    /** Every listed component, and Top Control itself, has a real license text. */
    @Test
    fun everyComponentHasALicenseText() {
        val project = file("topctl.licenses.project")
        val app = LicenseCatalog.appComponent("0", File(project, "LICENSE-MIT").readText(), File(project, "LICENSE-APACHE").readText())
        assertTrue(app.texts[0].text.contains("MIT License") && app.texts[1].text.contains("Apache License"))
        for (component in rust + android + app) {
            assertTrue("${component.id} has no license text", component.texts.isNotEmpty())
            for (text in component.texts) {
                assertTrue("${component.id}: the ${text.name} text is too short to be a license", text.text.length > 200)
            }
        }
    }

    /**
     * A license text from a template means the real copyright holder is missing: SPDX's `<<var;...>>`
     * placeholders, or a generic text such as "Copyright (c) <year> <copyright holders>".
     */
    @Test
    fun noLicenseTextIsAnUnfilledTemplate() {
        val placeholders = listOf("<<", "<year>", "<copyright holders>", "<owner>", "[yyyy] [name of copyright owner]")
        for (component in rust + android) {
            for (text in component.texts) {
                // The Apache appendix shows how to fill in the notice; that one line is the license's own.
                val body = text.text.replace("Copyright [yyyy] [name of copyright owner]", "")
                for (placeholder in placeholders) {
                    assertTrue("${component.id}: ${text.name} has the placeholder $placeholder", !body.contains(placeholder))
                }
            }
        }
    }

    /** Top Control's own crates aren't listed as third-party crates, whatever generic text they would get. */
    @Test
    fun topControlsOwnCratesAreNotListed() {
        assertEquals(emptyList<String>(), rust.map { it.id }.filter { it.startsWith("topctl-") })
    }
}
