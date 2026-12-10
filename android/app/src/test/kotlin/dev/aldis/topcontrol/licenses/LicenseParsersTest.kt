package dev.aldis.topcontrol.licenses

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/** Runs [block], which has to refuse with a [LicenseDataException] whose message says [reason]. */
private fun assertRefused(reason: String, block: () -> Any?) {
    val e = assertThrows(LicenseDataException::class.java) { block() }
    assertTrue("the message was: ${e.message}", e.message.orEmpty().contains(reason))
}

private val RUST_TWO_LICENSES = """
@@@LICENSE
id: Apache-2.0
name: Apache License 2.0
crate: dual|1.0.0|MIT OR Apache-2.0|https://example.org/dual
@@@TEXT

   Apache text
   second line

@@@LICENSE
id: MIT
name: MIT License
crate: dual|1.0.0|MIT OR Apache-2.0|https://example.org/dual
crate: mit-only|2.1.0|MIT|
@@@TEXT
Copyright (c) Someone

MIT text
""".trimStart()

class RustLicenseListTest {
    /** A crate under two license files gets both texts once; crates sort by name. */
    @Test
    fun mergesTheTextsOfOneCrate() {
        val crates = RustLicenseList.parse(RUST_TWO_LICENSES)
        assertEquals(listOf("dual", "mit-only"), crates.map { it.id })
        val dual = crates.first()
        assertEquals("1.0.0", dual.version)
        assertEquals("MIT OR Apache-2.0", dual.licenseLabel)
        assertEquals(listOf("Apache License 2.0", "MIT License"), dual.texts.map { it.name })
        assertEquals("   Apache text\n   second line", dual.texts[0].text)
        assertEquals("Copyright (c) Someone\n\nMIT text", dual.texts[1].text)
        assertEquals(listOf("MIT License"), crates[1].texts.map { it.name })
    }

    /** A license text with nothing in it must not become a component with an empty text. */
    @Test
    fun rejectsAnEmptyText() {
        val data = "@@@LICENSE\nid: MIT\nname: MIT License\ncrate: a|1|MIT|\n@@@TEXT\n\n"
        assertRefused("text is empty") { RustLicenseList.parse(data) }
    }

    /** A text that no crate uses means the data is damaged, not that there is nothing to show. */
    @Test
    fun rejectsATextWithoutCrates() {
        val data = "@@@LICENSE\nid: MIT\nname: MIT License\n@@@TEXT\ntext\n"
        assertRefused("covers no crate") { RustLicenseList.parse(data) }
    }

    /** A record cut off before its text. */
    @Test
    fun rejectsATruncatedRecord() {
        val data = "@@@LICENSE\nid: MIT\nname: MIT License\ncrate: a|1|MIT|"
        assertRefused("no @@@TEXT") { RustLicenseList.parse(data) }
    }

    /** A crate line that lost a field is refused rather than shown half empty. */
    @Test
    fun rejectsAMalformedCrateLine() {
        val data = "@@@LICENSE\nid: MIT\nname: MIT License\ncrate: a|1\n@@@TEXT\ntext\n"
        assertRefused("bad crate line") { RustLicenseList.parse(data) }
    }

    /** Something other than a license record where one should start (a different file, a changed template). */
    @Test
    fun rejectsStrayText() {
        // Read as a record's first line, this would otherwise parse as a record.
        assertRefused("expected @@@LICENSE") { RustLicenseList.parse("stray\nname: MIT License\ncrate: a|1|MIT|\n@@@TEXT\ntext\n") }
    }

    /** A line the template doesn't write inside a record. */
    @Test
    fun rejectsAnUnknownRecordLine() {
        val data = "@@@LICENSE\nid: MIT\nname: MIT License\nlicensee: someone\ncrate: a|1|MIT|\n@@@TEXT\ntext\n"
        assertRefused("unexpected line") { RustLicenseList.parse(data) }
    }

    /** A record without the license's name can't be shown under a heading. */
    @Test
    fun rejectsARecordWithoutAName() {
        val data = "@@@LICENSE\nid: MIT\ncrate: a|1|MIT|\n@@@TEXT\ntext\n"
        assertRefused("no name") { RustLicenseList.parse(data) }
    }

    /** No data at all (the generator didn't run) is an error, not an empty list. */
    @Test
    fun rejectsEmptyData() {
        assertRefused("list is empty") { RustLicenseList.parse("") }
    }
}

private fun androidJson(libraries: String, licenses: String) = """{"libraries":[$libraries],"licenses":{$licenses}}"""

private const val APACHE = """"Apache-2.0":{"name":"Apache License 2.0","content":"  Apache text  "}"""

class AndroidLicenseListTest {
    /** Libraries come out sorted, with their license text and a label of the license ids. */
    @Test
    fun readsLibrariesAndTheirTexts() {
        val data = androidJson(
            """{"uniqueId":"b:two","artifactVersion":"2.0","name":"Two","licenses":["Apache-2.0"]},
               {"uniqueId":"a:one","artifactVersion":"1.0","licenses":["Apache-2.0","MIT"]}""",
            """$APACHE,"MIT":{"name":"MIT License","content":"MIT text"}""",
        )
        val libraries = AndroidLicenseList.parse(data)
        assertEquals(listOf("a:one", "b:two"), libraries.map { it.id })
        assertEquals("a:one", libraries[0].title)
        assertEquals("Two", libraries[1].title)
        assertEquals("Apache-2.0, MIT", libraries[0].licenseLabel)
        assertEquals(listOf("Apache text", "MIT text"), libraries[0].texts.map { it.text })
    }

    /** A library with no license is refused, not listed without one. */
    @Test
    fun rejectsALibraryWithoutALicense() {
        val data = androidJson("""{"uniqueId":"a:one","artifactVersion":"1.0","licenses":[]}""", APACHE)
        assertRefused("a:one has no license") { AndroidLicenseList.parse(data) }
    }

    /** A library naming a license the list has no text for. */
    @Test
    fun rejectsAnUnknownLicenseId() {
        val data = androidJson("""{"uniqueId":"a:one","artifactVersion":"1.0","licenses":["GPL-3.0"]}""", APACHE)
        assertRefused("unknown license GPL-3.0") { AndroidLicenseList.parse(data) }
    }

    /** A license with a blank text. */
    @Test
    fun rejectsABlankText() {
        val data = androidJson(
            """{"uniqueId":"a:one","artifactVersion":"1.0","licenses":["Apache-2.0"]}""",
            """"Apache-2.0":{"name":"Apache License 2.0","content":"   "}""",
        )
        assertRefused("text is empty") { AndroidLicenseList.parse(data) }
    }

    /** A library entry without an id, or that isn't an object at all. */
    @Test
    fun rejectsAMalformedLibrary() {
        val unnamed = androidJson("""{"artifactVersion":"1.0","licenses":["Apache-2.0"]}""", APACHE)
        assertRefused("no uniqueId") { AndroidLicenseList.parse(unnamed) }
        assertRefused("not an object") { AndroidLicenseList.parse(androidJson("42", APACHE)) }
    }

    /** Text that isn't the expected JSON, or lacks a part of it, is reported as damaged data. */
    @Test
    fun rejectsDamagedJson() {
        assertRefused("not valid JSON") { AndroidLicenseList.parse("{not json") }
        assertRefused("not valid JSON") { AndroidLicenseList.parse("[]") }
        val oneLibrary = """{"uniqueId":"a:one","artifactVersion":"1.0","licenses":["Apache-2.0"]}"""
        assertRefused("no licenses") { AndroidLicenseList.parse("""{"libraries":[$oneLibrary]}""") }
        assertRefused("no libraries in") { AndroidLicenseList.parse("""{"licenses":{$APACHE}}""") }
        assertRefused("has no libraries") { AndroidLicenseList.parse(androidJson("", APACHE)) }
    }
}

class LicenseCatalogTest {
    /** Top Control's own entry carries both its licenses; an empty file is refused. */
    @Test
    fun appComponentHoldsBothLicenses() {
        val app = LicenseCatalog.appComponent("1.2.3", "mit text\n", "apache text\n")
        assertEquals(listOf("mit text", "apache text"), app.texts.map { it.text })
        assertEquals("1.2.3", app.version)
        assertRefused("text of Top Control is empty") { LicenseCatalog.appComponent("1", "mit", " \n") }
    }

    /** find() looks a component up by the key the list screen saves across rotation. */
    @Test
    fun findsByKey() {
        val app = LicenseCatalog.appComponent("1", "mit", "apache")
        val rust = RustLicenseList.parse(RUST_TWO_LICENSES)
        val catalog = LicenseCatalog(app, emptyList(), rust)
        assertEquals(rust[1], catalog.find(rust[1].key))
        assertEquals(app, catalog.find(app.key))
        assertEquals(null, catalog.find("RUST:nothing:0"))
    }
}
