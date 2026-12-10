package dev.aldis.topcontrol.licenses

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject

/**
 * Reads the Android half of the license list: the aboutlibraries.json the
 * AboutLibraries plugin generates from the runtime classpath. It holds
 * `libraries` (each with a `uniqueId`, an `artifactVersion` and the ids of its
 * `licenses`) and a `licenses` map from id to name and full text.
 */
object AndroidLicenseList {
    fun parse(data: String): List<Component> {
        val root = try {
            Json.parseToJsonElement(data).jsonObject
        } catch (e: IllegalArgumentException) {
            throw LicenseDataException("the Android license list is not valid JSON: ${e.message}")
        }
        val licenses = root["licenses"] as? JsonObject ?: throw LicenseDataException("no licenses in the Android list")
        val libraries = root["libraries"] as? JsonArray ?: throw LicenseDataException("no libraries in the Android list")
        if (libraries.isEmpty()) throw LicenseDataException("the Android list has no libraries")
        return libraries.map { element ->
            val library = element as? JsonObject ?: throw LicenseDataException("a library entry is not an object")
            val id = library.string("uniqueId") ?: throw LicenseDataException("a library has no uniqueId")
            val ids = (library["licenses"] as? JsonArray)?.mapNotNull { (it as? JsonPrimitive)?.contentOrNull }.orEmpty()
            if (ids.isEmpty()) throw LicenseDataException("$id has no license")
            val texts = ids.map { licenseId ->
                val license = licenses[licenseId] as? JsonObject ?: throw LicenseDataException("$id names the unknown license $licenseId")
                val text = license.string("content")?.trim()
                if (text.isNullOrEmpty()) throw LicenseDataException("the $licenseId text is empty ($id)")
                LicenseText(license.string("name") ?: licenseId, text)
            }
            Component(
                origin = Origin.ANDROID,
                id = id,
                title = library.string("name")?.takeIf { it.isNotBlank() } ?: id,
                version = library.string("artifactVersion").orEmpty(),
                licenseLabel = ids.joinToString(", "),
                texts = texts,
            )
        }.sortedBy { it.id }
    }

    private fun JsonObject.string(key: String): String? = (this[key] as? JsonPrimitive)?.contentOrNull
}
