# F-Droid submission: merge request text

A draft for the owner, who submits it. Nothing in the build reads this folder.

## Before opening the merge request

1. Tag the release that ships the Android app (the draft assumes `v0.6.0`, versionCode 600). If it is another version, change `versionName`, `versionCode`, `CurrentVersion` and `CurrentVersionCode` in `dev.aldis.topcontrol.yml`, and rename `fastlane/metadata/android/en-US/changelogs/600.txt` to the new versionCode before tagging (F-Droid reads the fastlane folder from the tag).
2. Replace `commit: v0.6.0` with the tag's full commit hash (`git rev-parse 'v0.6.0^{commit}'`); F-Droid wants the full hash, not a tag.
3. Fork https://gitlab.com/fdroid/fdroiddata (public fork, unprotected branch), copy `dev.aldis.topcontrol.yml` to `metadata/dev.aldis.topcontrol.yml`, and check it with `fdroid readmeta`, `fdroid lint dev.aldis.topcontrol` and `fdroid rewritemeta dev.aldis.topcontrol` (no changes expected) in the fork. Optionally run `fdroid build` in F-Droid's buildserver container (`registry.gitlab.com/fdroid/fdroidserver:buildserver-trixie`, steps as in fdroiddata's `.gitlab-ci.yml` job "fdroid build"); this draft built there from a test tag on 2026-12-10.
4. Publish the GitHub release (release.yml leaves it a draft) before opening the merge request, and never replace its APK afterwards: F-Droid downloads `topcontrol-android-aarch64.apk` from the release (`Binaries:` in the recipe), builds the same tag itself, and publishes our signed APK only if its build matches it byte for byte and the APK is signed by the baseline key in `AllowedAPKSigningKeys`. A draft release's asset isn't public, so F-Droid's build would fail to download it. See "Signing" below for what has to stay identical.

Title: `New app: Top Control`

## Body (paste from here)

## Abstract for new app inclusion

### Please introduce the functions and usage of your app in summary, and also attach some screenshots.

Top Control is an unofficial app for the TOPPING E50 II DAC. With the DAC plugged into the phone over USB, it shows the DAC's status and controls volume (within a floor and ceiling the user sets), mute, standby, input, output and PEQ preset, talking to the DAC's HID control channel directly. While media plays through the E50 II, the phone's volume keys step the DAC's volume by 0.5 dB, also in the background and with the screen off (a `connectedDevice` foreground service with a media session), and Android's media volume is held at its maximum after the DAC is first turned down by the same amount. Every write goes through the same Rust guard code as the project's desktop app and CLI (`topctl-device`, through UniFFI): a ceiling, no single raise above 6 dB, and a check against a fresh settings read. The app has no internet permission and no tracking.

Screenshots: see `fastlane/metadata/android/en-US/images/phoneScreenshots/` in the source repository.

### Please elaborate why you wrote this app. Please highlight the unique functions it provides over other similar apps in F-Droid.

TOPPING offers a web control page for the E50 II, not an Android app, and F-Droid has no app for TOPPING DACs. Top Control controls the DAC's own volume from the phone, including through the volume keys, so the phone's media volume can stay at its maximum while the DAC does the attenuation, within limits the user sets.

## Checklist

### Policy

* [x] The app complies with the [inclusion policy](https://f-droid.org/docs/Inclusion_Policy). _Pay special attention to Quality point 6._
* [x] The original app author has been notified (and does not oppose the inclusion). If you are not the author, please paste the link of the reply from the author. (I am the author.)
* [x] The upstream app source code repo contains the app metadata in a [Fastlane](https://gitlab.com/snippets/1895688) or [Triple-T](https://gitlab.com/snippets/1901490) folder structure. The summary and description must be included and images, icon, and changelog should also be provided for better user experience. The `en-US` locale must be included. (`fastlane/metadata/android/en-US/`)

### Docs

* [x] Please read [the guide](https://gitlab.com/fdroid/fdroiddata/-/blob/master/CONTRIBUTING.md) first if this is your first contribution.
* [x] Please make sure your metadata follows the best practice in [our templates](https://gitlab.com/fdroid/fdroiddata/tree/master/templates).
* [x] Please read the [Build Metadata Reference](https://f-droid.org/docs/Build_Metadata_Reference/) and make sure your metadata is valid.
* [x] Please read the [Quick Start Guide](https://f-droid.org/en/docs/Submitting_to_F-Droid_Quick_Start_Guide/).

### Merge Request Setup

* [x] The title of this merge request should follow "New app: app name" format.
* [x] Please make sure your fdroiddata fork is public and your branch is not protected.
* [x] Please read [our Git guide](https://gitlab.com/fdroid/wiki/-/wikis/Tips-for-fdroiddata-contributors/Git-Usage) if you don't know how to rebase your branch. Don't rebase your branch if there is no conflict.
* [x] All related [fdroiddata](https://gitlab.com/fdroid/fdroiddata/issues) and [RFP issues](https://gitlab.com/fdroid/rfp/issues) have been referenced in this merge request (there are none).
* [x] Please only submit one app in one MR.

### Metadata

* [x] Metadata must be put in `metadata/<applicationId>.yml`.
* [x] Metadata must be a valid YAML file.
* [x] Metadata must use LF as line ending.
* [x] Don't add summary/description/changelog/images or anything that should be provided in upstream repo.
* [x] Releases are tagged and auto update is enabled unless there is a special reason.
* [x] There is an issue tracker and contact info of the author so that we can report bugs and contact the author.
* [x] An AuthorName must be added. It doesn't need to be the real name.
* [x] External repos are added as git submodules instead of srclibs. (There are none.)
* [x] Enable [Reproducible Builds](https://f-droid.org/docs/Reproducible_Builds). (`Binaries` and `AllowedAPKSigningKeys`; see "Signing" below.)
* [x] Setup abi split if the APK is large and the splitted ones can be much smaller. (The app is built for arm64-v8a only.)
* [x] Only the latest versions should be kept in the metadata before it's merged.
* [x] Don't add any disabled versions in the metadata.
* [x] The `commit` field should be the full hash. Please don't use tag or branch in commit.

### Pipeline

* [ ] All pipelines should pass.
* [ ] All warnings and errors in the Reports tab should be fixed or explained.
* [x] F-Droid CI runners are under GitLab's FOSS program, so there's no need for you to pay for any CI time.

### Notes for reviewers

* **Build.** The Gradle build itself compiles the Rust crate `crates/topctl-android` with cargo-ndk, generates its UniFFI Kotlin bindings with the crate's own `uniffi-bindgen` binary, and generates the Rust license list with cargo-about (`--offline`, after `cargo fetch --locked`). So the recipe only installs the toolchain: Debian's `rustup` package, gcc and libc6-dev (for build scripts) in `sudo`, the pattern recent Rust apps here use, the exact Rust release named by `rustToolchain` in `android/app/build.gradle.kts`, cargo-ndk 4.1.2, and the cargo-about version pinned in `android/app/build.gradle.kts`. Nothing generated or prebuilt is committed; F-Droid's scanner finds nothing to flag besides the Gradle wrapper it removes. Gradle repositories are `google()`, `mavenCentral()` and `gradlePluginPortal()` only. Crates come from crates.io through `Cargo.lock` (`--locked` everywhere).
* **Prebuilt native libraries from Maven.** The APK contains `libjnidispatch.so` from JNA's AAR (`net.java.dev.jna:jna`, LGPL-2.1-or-later or Apache-2.0, needed by UniFFI's Kotlin bindings) and the small native libraries of AndroidX `datastore` and `graphics-path`, all from Maven Central or Google's Maven.
* **Anti-features: none.** No `NonFreeNet` (no internet permission at all; the app talks only to the DAC over USB), no `Tracking` (no analytics, crash reporting or ads), no `NonFreeDep` (every dependency is free software; the license check in the build fails on any license that hasn't been reviewed). The DAC itself is proprietary hardware and firmware, which the app controls but doesn't download or depend on from the network.
* **License.** The project is dual-licensed MIT OR Apache-2.0. F-Droid's `License` field takes one identifier, the least restrictive one the whole app can be used under, so the recipe says `MIT`.
* **Auto update.** versionCode is X*10000 + Y*100 + Z of the workspace version and is written out in `android/app/build.gradle.kts` (the build fails if it doesn't match), which `UpdateCheckData` reads; versionName comes from the tag. Checked locally with `fdroid checkupdates --auto` against a test tag.
* **Signing (reproducible build).** F-Droid publishes the developer-signed APK from the GitHub release (`Binaries`), after checking that its own build of the tag matches it. The APK is signed with the developer's RSA 4096 key (v2 and v3.0; `AllowedAPKSigningKeys` is its certificate's SHA-256, the one fdroidserver reads) plus an APK Signature Scheme v3.2 hybrid block (RSA and ML-DSA-87, rotated from that key, for Android 17 and later). Tested with fdroidserver at the commit fdroiddata CI pins, in the buildserver-trixie container, against a test tag signed with throwaway keys made the same way: the build matched, signature copying verified, and the signer was the baseline key. F-Droid and GitHub installs therefore update each other.

## Signing: reproducible build with the developer's key

The recipe sets `Binaries` (the GitHub release's `topcontrol-android-aarch64.apk`) and `AllowedAPKSigningKeys: 72fae23cbcd792d6c57d076946076d9070f60dea3215066de52b3d15c99ea0f2` (the `topcontrol` baseline key, lower-case hex). F-Droid builds the tag, copies the release APK's signing block onto its own unsigned build (apksigcopier), and publishes the release APK only if that verifies and the APK's first v3 signer is the allowed key. Users can then move between F-Droid and GitHub installs without uninstalling. If F-Droid's build doesn't match, it publishes nothing for that version (it doesn't fall back to its own key), so a release must keep these identical between release.yml's android job and the recipe:

* the tag (the recipe's `commit`), with `Cargo.lock` bumped along with the version;
* the Rust release: `rustToolchain` in `android/app/build.gradle.kts`, which release.yml, CI and the recipe all read (rustc writes its version into the native library);
* NDK `30.0.16248370` (`ndkVersion`, the recipe's `ndk`, the workflows), cargo-ndk 4.1.2 (workflows and recipe) and cargo-about (`cargoAboutVersion`, read by the recipe);
* the Gradle wrapper and every Gradle dependency (fixed by the tag);
* a JDK whose zlib deflates like classic zlib: Temurin on GitHub (17) and Debian's OpenJDK on F-Droid (21) give identical APKs; a JDK linked against zlib-ng (Homebrew, Fedora) compresses differently, so a local build there won't match;
* the release build type as it is: R8 on, no ART baseline profile (`assets/dexopt/*`, which F-Droid's server didn't reproduce);
* signing that only adds a signing block: `sign-release-apk.sh` runs `zipalign -P 16 -f 4` (a no-op on Gradle's output) and `apksigner sign --alignment-preserved true` (without it, apksigner re-pads the entries and the copied signature no longer verifies).

Tested on 2026-12-10 with a local test tag `v0.6.0`: the unsigned APK from `fdroid build --test --on-server` in `registry.gitlab.com/fdroid/fdroidserver:buildserver-trixie` (JDK 21, Debian rustup, fdroidserver at fdroiddata CI's pinned commit) was byte-identical to a local build with Temurin 17 in another directory; with that local build signed through `sign-release-apk.sh` by throwaway keys made like the release keystore (RSA 4096 baseline, RSA 4096 and ML-DSA-87 hybrid), and served as `Binaries`, the same `fdroid build` reported "compared built binary to supplied reference binary successfully" and "supplied reference binary has allowed signer" with the throwaway baseline key's fingerprint. The v3.2 block comes along untouched: apksigcopier copies the whole APK Signing Block, F-Droid publishes the release APK file itself, and the container's apksigner (Debian's 35.0.2, which predates v3.2) verifies the v3.0 signature and only warns about one v3 attribute it doesn't know (`0xbf940529`, from the hybrid signing). fdroidserver reads the signer from v3.0, so the baseline key is the one `AllowedAPKSigningKeys` names. Without `--alignment-preserved` the same check fails with "verification of APK with copied signature failed". What is still untested: a build on GitHub's runner itself (the same JDK, Temurin 17, was used locally), and F-Droid's production signing server.
