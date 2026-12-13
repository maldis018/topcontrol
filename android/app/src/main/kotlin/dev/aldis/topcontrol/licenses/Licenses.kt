package dev.aldis.topcontrol.licenses

/** Where a component in the license list comes from. */
enum class Origin { PROJECT, ANDROID, RUST }

/** One license text: the name it goes by, and the full text. */
data class LicenseText(val name: String, val text: String)

/**
 * A third-party component (or Top Control itself) and the license texts it
 * is shipped under.
 *
 * [id] is what the build graph calls it (a Maven group:artifact, a crate
 * name); [title] is what the screen shows. [licenseLabel] is a short summary
 * such as "MIT OR Apache-2.0"; [texts] always has at least one entry.
 */
data class Component(
    val origin: Origin,
    val id: String,
    val title: String,
    val version: String,
    val licenseLabel: String,
    val texts: List<LicenseText>,
) {
    /** Unique among the components of one list, and stable across runs. */
    val key: String get() = "${origin.name}:$id:$version"
}

/** The generated license data is damaged or incomplete. */
class LicenseDataException(message: String) : Exception(message)
