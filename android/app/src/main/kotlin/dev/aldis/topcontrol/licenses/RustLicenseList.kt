package dev.aldis.topcontrol.licenses

/**
 * Reads the Rust half of the license list, which the build generates from
 * cargo-about with licenses/about.hbs. Its records look like
 *
 * ```
 * @@@LICENSE
 * id: MIT
 * name: MIT License
 * crate: name|version|license expression|repository
 * crate: ...
 * @@@TEXT
 * the license text, up to the next @@@LICENSE line
 * ```
 *
 * one per distinct license text, naming every crate that text covers. A
 * crate under two texts (a dual license with a file for each) gets both.
 */
object RustLicenseList {
    private const val LICENSE = "@@@LICENSE"
    private const val TEXT = "@@@TEXT"

    fun parse(data: String): List<Component> {
        if (data.isBlank()) throw LicenseDataException("the Rust license list is empty")
        val byCrate = LinkedHashMap<String, Builder>()
        val lines = data.lines()
        var i = 0
        while (i < lines.size) {
            if (lines[i].isEmpty()) {
                i++
                continue
            }
            if (lines[i] != LICENSE) throw LicenseDataException("expected $LICENSE at line ${i + 1}: ${lines[i]}")
            i++
            var name: String? = null
            val crates = mutableListOf<List<String>>()
            while (i < lines.size && lines[i] != TEXT) {
                val line = lines[i]
                when {
                    line.startsWith("name: ") -> name = line.removePrefix("name: ")
                    line.startsWith("crate: ") -> {
                        val fields = line.removePrefix("crate: ").split("|")
                        if (fields.size != 4) throw LicenseDataException("bad crate line: $line")
                        crates += fields
                    }
                    line.startsWith("id: ") -> Unit
                    else -> throw LicenseDataException("unexpected line in a license record: $line")
                }
                i++
            }
            if (i >= lines.size) throw LicenseDataException("a license record has no $TEXT")
            i++
            val start = i
            while (i < lines.size && lines[i] != LICENSE) i++
            val text = lines.subList(start, i).joinToString("\n").trimStart('\n').trimEnd()
            if (name == null) throw LicenseDataException("a license record has no name")
            if (crates.isEmpty()) throw LicenseDataException("the $name text covers no crate")
            if (text.isBlank()) throw LicenseDataException("the $name text is empty")
            for ((crate, version, expression, _) in crates) {
                byCrate.getOrPut("$crate $version") { Builder(crate, version, expression) }
                    .texts += LicenseText(name, text)
            }
        }
        return byCrate.values.map { it.build() }.sortedBy { it.id }
    }

    private class Builder(val crate: String, val version: String, val expression: String) {
        val texts = mutableListOf<LicenseText>()

        fun build() = Component(Origin.RUST, crate, crate, version, expression, texts)
    }
}
