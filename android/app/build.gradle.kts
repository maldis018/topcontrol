import com.android.build.api.artifact.SingleArtifact
import org.gradle.process.ExecOperations
import javax.inject.Inject

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

android {
    namespace = "dev.aldis.topcontrol"
    // The CI job android (apk) installs this platform and NDK: change
    // .github/workflows/ci.yml with them.
    compileSdk = 37
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "dev.aldis.topcontrol"
        minSdk = 29
        targetSdk = 37
        versionCode = 1
        versionName = "0.1.0"
        // The phone (and every current Android phone) is arm64.
        ndk { abiFilters += "arm64-v8a" }
    }

    buildFeatures { buildConfig = true }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    // UniFFI's Kotlin bindings call into libtopctl_android.so through JNA.
    implementation(variantOf(libs.jna) { artifactType("aar") })
    // The session's StateFlow (TopControlApp.views) and the saved volume limits.
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.datastore.preferences)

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
// - CARGO (default $CARGO_HOME/bin/cargo).
// The NDK is the one AGP resolves for ndkVersion above.
// ---------------------------------------------------------------------------

val repoRoot: File = (System.getenv("TOPCTL_REPO_ROOT")?.takeIf { it.isNotBlank() }?.let(::File) ?: rootDir.parentFile)
    .canonicalFile
val hostCargoHome: String = (System.getenv("CARGO_HOME")?.takeIf { it.isNotBlank() }?.let(::File)
    ?: File(System.getProperty("user.home"), ".cargo")).canonicalPath
val hostCargo: String = System.getenv("CARGO")?.takeIf { it.isNotBlank() } ?: "$hostCargoHome/bin/cargo"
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
        cargo(*args.toTypedArray(), env = mapOf("ANDROID_NDK_HOME" to ndkDir.get().asFile.path))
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
