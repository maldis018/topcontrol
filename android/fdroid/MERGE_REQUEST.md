# F-Droid submission: merge request text

A draft for the owner, who submits it. Nothing in the build reads this folder.

## Before opening the merge request

1. Tag the release that ships the Android app (the draft assumes `v0.6.0`, versionCode 600). If it is another version, change `versionName`, `versionCode`, `CurrentVersion` and `CurrentVersionCode` in `dev.aldis.topcontrol.yml`, and rename `fastlane/metadata/android/en-US/changelogs/600.txt` to the new versionCode before tagging (F-Droid reads the fastlane folder from the tag).
2. Replace `commit: v0.6.0` with the tag's full commit hash (`git rev-parse 'v0.6.0^{commit}'`); F-Droid wants the full hash, not a tag.
3. Add at least one phone screenshot to `fastlane/metadata/android/en-US/images/phoneScreenshots/` (in the tagged release), or the app won't show on F-Droid's Latest tab.
4. Fork https://gitlab.com/fdroid/fdroiddata (public fork, unprotected branch), copy `dev.aldis.topcontrol.yml` to `metadata/dev.aldis.topcontrol.yml`, and check it with `fdroid readmeta`, `fdroid lint dev.aldis.topcontrol` and `fdroid rewritemeta dev.aldis.topcontrol` (no changes expected) in the fork. Optionally run `fdroid build` in F-Droid's buildserver container (`registry.gitlab.com/fdroid/fdroidserver:buildserver-trixie`, steps as in fdroiddata's `.gitlab-ci.yml` job "fdroid build"); this draft built there from a test tag on 2026-12-10.
5. Decide on reproducible builds (below) before the first F-Droid build: once F-Droid has published under its own key, switching to your key means users reinstall.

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
* [ ] Enable [Reproducible Builds](https://f-droid.org/docs/Reproducible_Builds). (See "Signing" below.)
* [x] Setup abi split if the APK is large and the splitted ones can be much smaller. (The app is built for arm64-v8a only.)
* [x] Only the latest versions should be kept in the metadata before it's merged.
* [x] Don't add any disabled versions in the metadata.
* [x] The `commit` field should be the full hash. Please don't use tag or branch in commit.

### Pipeline

* [ ] All pipelines should pass.
* [ ] All warnings and errors in the Reports tab should be fixed or explained.
* [x] F-Droid CI runners are under GitLab's FOSS program, so there's no need for you to pay for any CI time.

### Notes for reviewers

* **Build.** The Gradle build itself compiles the Rust crate `crates/topctl-android` with cargo-ndk, generates its UniFFI Kotlin bindings with the crate's own `uniffi-bindgen` binary, and generates the Rust license list with cargo-about (`--offline`, after `cargo fetch --locked`). So the recipe only installs the toolchain: Debian's `rustup` package, gcc and libc6-dev (for build scripts) in `sudo`, the pattern recent Rust apps here use, the Rust version from the workspace `rust-version`, cargo-ndk 4.1.2, and the cargo-about version pinned in `android/app/build.gradle.kts`. Nothing generated or prebuilt is committed; F-Droid's scanner finds nothing to flag besides the Gradle wrapper it removes. Gradle repositories are `google()`, `mavenCentral()` and `gradlePluginPortal()` only. Crates come from crates.io through `Cargo.lock` (`--locked` everywhere).
* **Prebuilt native libraries from Maven.** The APK contains `libjnidispatch.so` from JNA's AAR (`net.java.dev.jna:jna`, LGPL-2.1-or-later or Apache-2.0, needed by UniFFI's Kotlin bindings) and the small native libraries of AndroidX `datastore` and `graphics-path`, all from Maven Central or Google's Maven.
* **Anti-features: none.** No `NonFreeNet` (no internet permission at all; the app talks only to the DAC over USB), no `Tracking` (no analytics, crash reporting or ads), no `NonFreeDep` (every dependency is free software; the license check in the build fails on any license that hasn't been reviewed). The DAC itself is proprietary hardware and firmware, which the app controls but doesn't download or depend on from the network.
* **License.** The project is dual-licensed MIT OR Apache-2.0. F-Droid's `License` field takes one identifier, the least restrictive one the whole app can be used under, so the recipe says `MIT`.
* **Auto update.** versionCode is X*10000 + Y*100 + Z of the workspace version and is written out in `android/app/build.gradle.kts` (the build fails if it doesn't match), which `UpdateCheckData` reads; versionName comes from the tag. Checked locally with `fdroid checkupdates --auto` against a test tag.
* **Signing.** GitHub releases are signed with the developer's key plus an APK Signature Scheme v3.2 hybrid block (RSA and ML-DSA-87). The F-Droid build is signed with F-Droid's key, so F-Droid installs and GitHub installs can't update each other; the project's README tells users to stick to one source.

## Signing: F-Droid's key or the developer's

Two options, and the choice is hard to undo once F-Droid has published a build:

* **F-Droid signs (the draft as it stands).** Nothing more to do. Users who switch between GitHub and F-Droid builds must uninstall first (losing the app's saved volume limits).
* **Reproducible builds with the developer's signature.** F-Droid builds the APK, compares it with the GitHub release's APK, and publishes the GitHub one. fdroidserver's apksigcopier copies the whole APK Signing Block, so the v3.2 hybrid block would come along, and the release signing's `zipalign -P 16` is a no-op on this APK (checked), so the signed APK minus its signature is exactly Gradle's output. What it needs: `Binaries: https://github.com/maldis018/topcontrol/releases/download/v%v/topcontrol-android-aarch64.apk` and `AllowedAPKSigningKeys: 72fae23cbcd792d6c57d076946076d9070f60dea3215066de52b3d15c99ea0f2` (the baseline key, lower-case hex) in the recipe, and a GitHub release build that matches F-Droid's byte for byte: the same Rust release (both builds have to resolve `1.100` to the same 1.100.x; release.yml uses dtolnay's `stable`), NDK 30.0.16248370 and cargo-ndk. Two builds of one commit in different directories and CARGO_HOMEs on one machine already match, also with Gradle on JDK 17 against JDK 27 (F-Droid's build server uses 21, release.yml 17); see `docs/android-release.md`. A dry run of `fdroid build` in F-Droid's buildserver container (2026-12-10, from a test tag) built the app, and its APK matched a local build of the same commit in every entry but two: `assets/dexopt/baseline.prof` and `baseline.profm`, the ART startup profile, which F-Droid's reproducible-builds page lists as sometimes not reproducible. Its suggested fix is to turn off the `ArtProfile` tasks in `build.gradle.kts` (the app then starts a little slower on first launch, until ART has profiled it), so this option needs that change too, and a check against GitHub's runner, which is untested. Also unverified: that F-Droid's apksigner accepts an APK carrying a v3.2 block it doesn't know. Try it with `fdroid build` in F-Droid's container against a real release before choosing this.
