import com.android.build.api.artifact.SingleArtifact
import com.mikepenz.aboutlibraries.plugin.StrictMode
import org.gradle.api.artifacts.component.ModuleComponentIdentifier
import org.gradle.api.artifacts.result.ResolvedComponentResult
import org.gradle.api.artifacts.result.ResolvedDependencyResult
import org.gradle.api.file.FileSystemOperations
import org.gradle.process.ExecOperations
import java.io.ByteArrayOutputStream
import javax.inject.Inject

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.aboutlibraries)
}

android {
    namespace = "dev.aldis.topcontrol"
    // CI's android (apk) job and release.yml's android job install this
    // platform and NDK: change both workflows with them.
    compileSdk = 37
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "dev.aldis.topcontrol"
        minSdk = 29
        targetSdk = 37
        versionName = Regex("""(?m)^version = "(.*)"$""").find(rootDir.resolveSibling("Cargo.toml").readText())?.groupValues?.get(1)?.takeIf { Regex("""\d+\.\d+\.\d+""").matches(it) } ?: error("the first version line in Cargo.toml must be x.y.z") // the workspace version, which release.yml checks against the tag
        // Written out, because F-Droid's update checker reads it from this line and
        // can't work it out from Cargo.toml. Raise it with the workspace version:
        // every build fails until it is X*10000 + Y*100 + Z for version X.Y.Z,
        // which rises with every release while Y and Z stay below 100
        // (check-apk-version.sh).
        versionCode = 500
        val schemeCode = versionName!!.split('.').map(String::toInt).let { (x, y, z) -> x * 10000 + y * 100 + z }
        if (versionCode != schemeCode) {
            throw GradleException(
                "Version $versionName in Cargo.toml needs versionCode = $schemeCode in android/app/build.gradle.kts (it is $versionCode)",
            )
        }
        // The phone (and every current Android phone) is arm64.
        ndk { abiFilters += "arm64-v8a" }
    }

    buildTypes {
        release {
            // R8 shrinks and optimizes the release APK, which makes up for the ART
            // baseline profile it leaves out (see the ArtProfile tasks below).
            // proguard-rules.pro keeps what JNA and the UniFFI bindings reach by
            // name from native code.
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }

    buildFeatures { buildConfig = true }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

aboutLibraries {
    // No network: the texts of the licenses in use are committed in licenses/aboutlibraries/licenses.
    offlineMode = true
    collect {
        // The text of each license in use, one JSON file per license (Apache-2.0 and
        // LGPL-2.1-or-later as the SPDX list has them; BSD-3-Clause is explained below).
        configPath = file("../licenses/aboutlibraries")
    }
    library {
        // A library whose POM names no license fails the build (strictMode alone only
        // judges the licenses a library names).
        requireLicense = true
    }
    license {
        // A library under any other license fails the build until someone has looked
        // at it and added the license here.
        strictMode = StrictMode.FAIL
        allowedLicenses.addAll("Apache-2.0", "LGPL-2.1-or-later")
        // Allowed for one library only, because licenses/aboutlibraries/licenses/BSD-3-Clause.json
        // replaces the generic text with protobuf's own (a copyright line is part of a BSD notice).
        allowedLicensesMap = mapOf(
            "BSD-3-Clause" to listOf("androidx.datastore:datastore-preferences-external-protobuf"),
        )
    }
}

dependencies {
    // UniFFI's Kotlin bindings call into libtopctl_android.so through JNA.
    implementation(variantOf(libs.jna) { artifactType("aar") })
    // The session's StateFlow (TopControlApp.views) and the saved volume limits.
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.datastore.preferences)
    // Reads the generated open-source license list (the datastore already depends on it).
    implementation(libs.kotlinx.serialization.json)

    // The UI: Jetpack Compose with Material 3. Icons are the core set only.
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    implementation(libs.compose.icons.core)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    testImplementation(libs.junit)
}

// ---------------------------------------------------------------------------
// Rust: build crates/topctl-android with cargo-ndk and generate its UniFFI
// Kotlin bindings, both into build/, before compilation. Nothing generated
// is committed.
//
// Paths come from the environment, so CI (or a local build against another
// checkout of the Rust crates) can point elsewhere:
// - TOPCTL_REPO_ROOT: the Cargo workspace to build (default: the repository
//   this android/ directory is in).
// - CARGO_HOME (default ~/.cargo; symlinks are resolved either way. On this machine
//   /home is a symlink to /var/home, and UniFFI's askama templates fail to
//   resolve through it). Its bin/ goes first on PATH, so build scripts use
//   rustup's toolchain, which has the Android target.
// - CARGO (default $CARGO_HOME/bin/cargo if there is one, else cargo on PATH).
// The NDK is the one AGP resolves for ndkVersion above.
//
// The native library is built with the checkout and CARGO_HOME remapped to
// fixed paths (see CargoNdkTask), so the release APK doesn't depend on where
// it was built. That needs the same tag, Rust toolchain (rustToolchain below),
// NDK and cargo-ndk on both sides, and a JDK whose zlib compresses like
// classic zlib (Temurin, Debian's OpenJDK; not one linked against zlib-ng). See
// docs/android-release.md, "F-Droid".
// ---------------------------------------------------------------------------

// The exact Rust release that builds the release APK. release.yml's android
// job, CI's android (apk) job and the F-Droid recipe read it from this line
// and install it, so GitHub's APK and F-Droid's build of the same tag match
// byte for byte: rustc writes its version into the library, so even a point
// release changes it. Gradle itself builds with whatever cargo it finds. Keep
// it at or above the workspace rust-version.
val rustToolchain = "1.100.1"

val repoRoot: File = (System.getenv("TOPCTL_REPO_ROOT")?.takeIf { it.isNotBlank() }?.let(::File) ?: rootDir.parentFile)
    .canonicalFile
val hostCargoHome: String = (System.getenv("CARGO_HOME")?.takeIf { it.isNotBlank() }?.let(::File)
    ?: File(System.getProperty("user.home"), ".cargo")).canonicalPath
val hostCargo: String = System.getenv("CARGO")?.takeIf { it.isNotBlank() }
    ?: File(hostCargoHome, "bin/cargo").takeIf { it.canExecute() }?.path
    // No cargo in CARGO_HOME/bin: Debian's rustup package (what F-Droid's build
    // server uses) puts it in /usr/bin, so take the one on PATH.
    ?: "cargo"
// Every workspace crate, not just topctl-android's dependencies today, so a
// new dependency can't leave a stale library up to date. Cargo itself
// decides what to rebuild.
val rustSources = fileTree(repoRoot) {
    include("Cargo.toml", "Cargo.lock", "crates/**", ".cargo/**", "rust-toolchain*")
    exclude("**/target/**")
}

/** Shared settings for the two cargo tasks. */
abstract class CargoTask : DefaultTask() {
    @get:Inject
    abstract val execOps: ExecOperations

    @get:Internal
    abstract val workDir: DirectoryProperty

    @get:Input
    abstract val cargo: Property<String>

    @get:Internal
    abstract val cargoHome: Property<String>

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val sources: ConfigurableFileCollection

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    /** Standard output of a cargo run, or null if it failed. */
    protected fun cargoText(vararg args: String): String? {
        val home = cargoHome.get()
        val out = ByteArrayOutputStream()
        val result = execOps.exec {
            workingDir = workDir.get().asFile
            environment("CARGO_HOME", home)
            environment("PATH", "$home/bin${File.pathSeparator}${System.getenv("PATH")}")
            commandLine(cargo.get(), *args)
            standardOutput = out
            isIgnoreExitValue = true
        }
        return if (result.exitValue == 0) out.toString(Charsets.UTF_8) else null
    }

    protected fun cargo(vararg args: String, env: Map<String, String> = emptyMap()) {
        val home = cargoHome.get()
        execOps.exec {
            workingDir = workDir.get().asFile
            environment("CARGO_HOME", home)
            environment("PATH", "$home/bin${File.pathSeparator}${System.getenv("PATH")}")
            env.forEach { (k, v) -> environment(k, v) }
            commandLine(cargo.get(), *args)
        }
    }
}

/** `cargo ndk` for arm64-v8a, into a jniLibs-shaped directory. */
abstract class CargoNdkTask : CargoTask() {
    @get:Input
    abstract val release: Property<Boolean>

    @get:Input
    abstract val minSdk: Property<Int>

    @get:Internal
    abstract val ndkDir: DirectoryProperty

    @TaskAction
    fun build() {
        val out = outputDir.get().asFile
        out.deleteRecursively()
        val args = mutableListOf(
            "ndk", "-t", "arm64-v8a", "-P", minSdk.get().toString(), "-o", out.path,
            "build", "--locked", "-p", "topctl-android",
        )
        if (release.get()) args += "--release"
        cargo(
            *args.toTypedArray(),
            env = mapOf(
                "ANDROID_NDK_HOME" to ndkDir.get().asFile.path,
                "CARGO_ENCODED_RUSTFLAGS" to rustflags().joinToString("\u001f"),
            ),
        )
    }

    /**
     * The caller's rustflags (CARGO_ENCODED_RUSTFLAGS, else RUSTFLAGS, the
     * order Cargo reads them in; CI sets RUSTFLAGS=-D warnings), plus
     * remappings of the checkout and CARGO_HOME. Panic messages carry source
     * paths, those of crates.io crates under CARGO_HOME, so without these the
     * library would differ with the directory it was built in. Passed encoded,
     * so a path with spaces stays one argument. Rustflags in Cargo config
     * files don't apply here: the environment overrides them.
     */
    private fun rustflags(): List<String> {
        val inherited = System.getenv("CARGO_ENCODED_RUSTFLAGS")
            ?.let { encoded -> if (encoded.isEmpty()) emptyList() else encoded.split('\u001f') }
            ?: System.getenv("RUSTFLAGS")?.trim()?.takeIf { it.isNotEmpty() }?.split(Regex("""\s+"""))
            ?: emptyList()
        // rustc applies the last remapping that matches, so CARGO_HOME's wins
        // if it is inside the checkout.
        return inherited + listOf(
            "--remap-path-prefix=${workDir.get().asFile.path}=/topcontrol",
            "--remap-path-prefix=${cargoHome.get()}=/cargo",
        )
    }
}

/** UniFFI's Kotlin bindings, generated from the built library's metadata. */
abstract class UniffiBindgenTask : CargoTask() {
    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val library: RegularFileProperty

    @TaskAction
    fun generate() {
        val out = outputDir.get().asFile
        out.deleteRecursively()
        cargo(
            "run", "--locked", "-p", "topctl-android", "--bin", "uniffi-bindgen", "--",
            "generate", "--library", library.get().asFile.path,
            "--language", "kotlin", "--no-format", "--out-dir", out.path,
        )
    }
}

// No ART baseline profile in the release APK (assets/dexopt/baseline.prof and
// .profm): it was the only part of the APK that came out different on
// F-Droid's build server, and F-Droid publishes our signed APK only if its
// own build of the tag matches it byte for byte (docs/android-release.md,
// "F-Droid"). The debug APK never had one.
// The tasks: mergeReleaseArtProfile, expandReleaseArtProfileWildcards (which
// hands the profile to R8) and compileReleaseArtProfile.
tasks.matching { it.name.contains("ReleaseArtProfile") }.configureEach {
    enabled = false
}

// ---------------------------------------------------------------------------
// Safety grep (scripts/safety-grep.sh). The source rules and the source
// manifest run before every build (preBuild). The manifest rule runs again
// on each variant's merged manifest, which only exists after manifest
// merging, and the variant's packaging waits for it, so no APK is built
// without both passing.
// ---------------------------------------------------------------------------

val safetyScript = rootDir.resolve("scripts/safety-grep.sh")

val safetyGrep = tasks.register<Exec>("safetyGrep") {
    description = "Safety grep over app/src and the source manifest."
    workingDir = rootDir
    inputs.file(safetyScript)
    inputs.dir("src")
    commandLine(safetyScript.path, rootDir.path)
}
tasks.named("preBuild") { dependsOn(safetyGrep) }

abstract class MergedManifestCheckTask : DefaultTask() {
    @get:Inject
    abstract val execOps: ExecOperations

    @get:InputFile
    abstract val script: RegularFileProperty

    @get:InputFile
    abstract val manifest: RegularFileProperty

    @get:OutputFile
    abstract val stamp: RegularFileProperty

    @TaskAction
    fun check() {
        execOps.exec { commandLine(script.get().asFile.path, "--manifest", manifest.get().asFile.path) }
        stamp.get().asFile.writeText("ok\n")
    }
}

androidComponents {
    val ndk = sdkComponents.ndkDirectory
    fun cargoNdkTask(taskName: String, dir: String, isRelease: Boolean, apiLevel: Int) =
        tasks.register<CargoNdkTask>(taskName) {
            workDir.set(repoRoot)
            cargo.set(hostCargo)
            cargoHome.set(hostCargoHome)
            sources.from(rustSources)
            release.set(isRelease)
            minSdk.set(apiLevel)
            ndkDir.set(ndk)
            outputDir.set(layout.buildDirectory.dir("rust/$dir/jniLibs"))
        }

    // The release profile strips symbols, UniFFI's metadata with them, so
    // the bindings always come from a dev-profile build. The API is the same.
    var bindingsLib: TaskProvider<CargoNdkTask>? = null

    onVariants { variant ->
        val name = variant.name.replaceFirstChar(Char::titlecase)
        val apiLevel = variant.minSdk.apiLevel
        val cargoNdk = cargoNdkTask("cargoNdk$name", variant.name, variant.buildType == "release", apiLevel)
        variant.sources.jniLibs?.addGeneratedSourceDirectory(cargoNdk, CargoNdkTask::outputDir)

        val lib = bindingsLib ?: cargoNdkTask("cargoNdkForBindings", "bindings", false, apiLevel)
            .also { bindingsLib = it }
        val bindgen = tasks.register<UniffiBindgenTask>("uniffiBindgen$name") {
            workDir.set(repoRoot)
            cargo.set(hostCargo)
            cargoHome.set(hostCargoHome)
            sources.from(rustSources)
            library.set(lib.flatMap { it.outputDir.file("arm64-v8a/libtopctl_android.so") })
            outputDir.set(layout.buildDirectory.dir("generated/uniffi/${variant.name}"))
        }
        variant.sources.kotlin?.addGeneratedSourceDirectory(bindgen, UniffiBindgenTask::outputDir)

        val manifestCheck = tasks.register<MergedManifestCheckTask>("safetyGrepMergedManifest$name") {
            script.set(safetyScript)
            manifest.set(variant.artifacts.get(SingleArtifact.MERGED_MANIFEST))
            stamp.set(layout.buildDirectory.file("safety/${variant.name}-merged-manifest.ok"))
        }
        // Both packagings: the APK and the app bundle.
        val packaging = setOf("package$name", "package${name}Bundle")
        tasks.matching { it.name in packaging }.configureEach { dependsOn(manifestCheck) }
    }
}

// ---------------------------------------------------------------------------
// Open-source licenses. The About screen's license list comes from the real
// dependency graphs at build time, in two halves:
// - Android/Kotlin libraries: the AboutLibraries plugin (applied above, with
//   the `aboutLibraries` block) reads the variant's runtime classpath and
//   writes res/raw/aboutlibraries.json. A library under a license that isn't
//   allowed there fails the build.
// - Rust crates: cargo-about reads the dependency graph of topctl-android for
//   the Android target and writes assets/licenses-rust.txt. A crate under a
//   license not in licenses/about.toml's `accepted` list, or one it can't
//   find a license for, fails the build.
// Top Control's own LICENSE files are copied into the assets too.
// LicensesCoverageTest checks both lists against the graphs they came from.
// ---------------------------------------------------------------------------

// Keep in step with the android (apk) job in .github/workflows/ci.yml.
val cargoAboutVersion = "0.9.3"
val rustAndroidTarget = "aarch64-linux-android"

/** cargo-about's license list for the crates in topctl-android's dependency graph (a superset of what the linker keeps in libtopctl_android.so, such as uniffi's bindgen-only crates). */
abstract class RustLicensesTask : CargoTask() {
    @get:Input
    abstract val aboutVersion: Property<String>

    @get:Input
    abstract val target: Property<String>

    @get:InputFile
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val config: RegularFileProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val template: RegularFileProperty

    @TaskAction
    fun generate() {
        val want = "cargo-about ${aboutVersion.get()}"
        val have = cargoText("about", "--version")?.trim()
        if (have != want) {
            throw GradleException(
                "The license list needs $want (found ${have ?: "none"}). " +
                    "Install it with: cargo install cargo-about --version ${aboutVersion.get()} --locked --features cli",
            )
        }
        val out = outputDir.get().asFile
        out.deleteRecursively()
        out.mkdirs()
        // cargo-about runs `cargo metadata` over the whole workspace (desktop crates
        // too), then reads each crate's license files, so every crate's sources have
        // to be downloaded first. `--offline` below keeps it from fetching anything.
        cargo("fetch", "--locked")
        cargo(
            // --fail: a crate whose license can't be read or found is an error, not a warning.
            "about", "generate", "--fail", "--locked", "--offline", "--target", target.get(),
            "-m", "crates/topctl-android/Cargo.toml",
            "-c", config.get().asFile.path,
            "-o", out.resolve("licenses-rust.txt").path,
            template.get().asFile.path,
        )
    }
}

/** The crates in topctl-android's dependency graph (cargo tree), without Top Control's own: the list the license list is checked against. */
abstract class RustCrateListTask : CargoTask() {
    @get:Input
    abstract val target: Property<String>

    @TaskAction
    fun list() {
        val text = cargoText(
            "tree", "-p", "topctl-android", "-e", "normal", "--target", target.get(),
            "--locked", "--prefix", "none", "--format", "{p}",
        ) ?: throw GradleException("cargo tree failed")
        // Top Control's own crates (printed with their path) are left out: the list
        // gets Top Control's own LICENSE files instead.
        val crates = text.lines().filter { it.isNotBlank() && !it.contains(" (/") }.map { line ->
            val (name, version) = line.trim().split(" ")
            "$name ${version.removePrefix("v")}"
        }.toSortedSet()
        val out = outputDir.get().asFile
        out.mkdirs()
        out.resolve("rust-crates.txt").writeText(crates.joinToString("\n", postfix = "\n"))
    }
}

/** group:name:version of every module in a variant's runtime classpath: the list AboutLibraries' output is checked against. */
abstract class ClasspathModulesTask : DefaultTask() {
    @get:Input
    abstract val modules: SetProperty<String>

    @get:OutputFile
    abstract val output: RegularFileProperty

    @TaskAction
    fun write() {
        output.get().asFile.writeText(modules.get().toSortedSet().joinToString("\n", postfix = "\n"))
    }
}

/** Top Control's own license files, for the assets. */
abstract class ProjectLicensesTask : DefaultTask() {
    @get:Inject
    abstract val fileSystem: FileSystemOperations

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.NAME_ONLY)
    abstract val licenseFiles: ConfigurableFileCollection

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    @TaskAction
    fun copy() {
        fileSystem.sync {
            from(licenseFiles)
            into(outputDir)
        }
    }
}

val licensesDir = layout.buildDirectory.dir("generated/licenses")

val rustLicenses = tasks.register<RustLicensesTask>("rustLicenses") {
    description = "License texts of the Rust crates in topctl-android's dependency graph (cargo-about)."
    workDir.set(repoRoot)
    cargo.set(hostCargo)
    cargoHome.set(hostCargoHome)
    sources.from(rustSources)
    aboutVersion.set(cargoAboutVersion)
    target.set(rustAndroidTarget)
    config.set(rootDir.resolve("licenses/about.toml"))
    template.set(rootDir.resolve("licenses/about.hbs"))
    outputDir.set(licensesDir.map { it.dir("rust") })
}

val projectLicenses = tasks.register<ProjectLicensesTask>("projectLicenses") {
    description = "Top Control's own license files."
    licenseFiles.from(repoRoot.resolve("LICENSE-MIT"), repoRoot.resolve("LICENSE-APACHE"))
    outputDir.set(licensesDir.map { it.dir("project") })
}

val rustCrateList = tasks.register<RustCrateListTask>("rustCrateList") {
    description = "The Rust crates in topctl-android's dependency graph (cargo tree)."
    workDir.set(repoRoot)
    cargo.set(hostCargo)
    cargoHome.set(hostCargoHome)
    sources.from(rustSources)
    target.set(rustAndroidTarget)
    outputDir.set(layout.buildDirectory.dir("licenses-check/rust"))
}

val releaseModules = tasks.register<ClasspathModulesTask>("releaseRuntimeModules") {
    description = "The modules in the release runtime classpath."
    modules.set(
        configurations.named("releaseRuntimeClasspath").flatMap { config ->
            config.incoming.resolutionResult.rootComponent.map { root ->
                val seen = LinkedHashSet<ResolvedComponentResult>()
                fun walk(component: ResolvedComponentResult) {
                    if (!seen.add(component)) return
                    component.dependencies.filterIsInstance<ResolvedDependencyResult>().forEach { walk(it.selected) }
                }
                walk(root)
                seen.mapNotNull { component ->
                    (component.id as? ModuleComponentIdentifier)?.let { "${it.group}:${it.module}:${it.version}" }
                }
            }
        },
    )
    output.set(layout.buildDirectory.file("licenses-check/release-runtime-modules.txt"))
}

androidComponents {
    onVariants { variant ->
        variant.sources.assets?.addGeneratedSourceDirectory(rustLicenses, RustLicensesTask::outputDir)
        variant.sources.assets?.addGeneratedSourceDirectory(projectLicenses, ProjectLicensesTask::outputDir)
    }
}

// The coverage test reads the generated lists and the graphs they should
// match from these files.
android.testOptions.unitTests.all { test ->
    val releaseList = layout.buildDirectory.file("generated/aboutLibraries/release/res/raw/aboutlibraries.json")
    // As inputs, so a change to the lists runs the tests again (this also runs the tasks first).
    test.inputs.files(rustLicenses, projectLicenses, rustCrateList, releaseModules, tasks.named("prepareLibraryDefinitionsRelease"))
        .withPropertyName("licenseData")
    test.systemProperty("topctl.licenses.rust", rustLicenses.get().outputDir.file("licenses-rust.txt").get().asFile.path)
    test.systemProperty("topctl.licenses.rustCrates", rustCrateList.get().outputDir.file("rust-crates.txt").get().asFile.path)
    test.systemProperty("topctl.licenses.android", releaseList.get().asFile.path)
    test.systemProperty("topctl.licenses.androidModules", releaseModules.get().output.get().asFile.path)
    test.systemProperty("topctl.licenses.project", projectLicenses.get().outputDir.get().asFile.path)
}
