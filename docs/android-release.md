# Android release signing

How release APKs of the Android app (package `dev.aldis.topcontrol`) are signed, and what the owner keeps for it. The release workflow (`.github/workflows/release.yml`, job `android arm64`) builds and signs the APK on every `v*` tag; the scripts are in `android/scripts/`.

## The keystore

One PKCS12 file, `topcontrol-release.p12`, protected by one store password. Each key's password is the store password (PKCS12 has one). Every key is valid for 10000 days.

| Alias | Algorithm | Role |
|---|---|---|
| `topcontrol` | RSA 4096 | Baseline signer: the v2 and v3 signatures every Android version checks (minSdk is 29, so no v1). The key to register with Google. |
| `topcontrol-hybrid-rsa` | RSA 4096 | Classical half of the APK Signature Scheme v3.2 hybrid block. A separate key from the baseline, as v3.2 requires. |
| `topcontrol-hybrid-mldsa` | ML-DSA-87 | Post-quantum half of the v3.2 hybrid block (Android 17 and later). |

SHA-256 certificate fingerprints:

| Alias | SHA-256 |
|---|---|
| `topcontrol` | `72:FA:E2:3C:BC:D7:92:D6:C5:7D:07:69:46:07:6D:90:70:F6:0D:EA:32:15:06:6D:E5:2B:3D:15:C9:9E:A0:F2` |
| `topcontrol-hybrid-rsa` | `F1:FC:B8:E8:3A:58:A2:04:D5:1D:70:FB:62:29:48:6D:0F:11:7F:DA:AC:2F:C3:34:B3:8C:1B:A6:FC:E2:CF:38` |
| `topcontrol-hybrid-mldsa` | `62:A5:A2:DD:6B:80:F9:D7:13:21:F0:5B:FC:E7:1F:F1:FC:F1:9A:AF:0B:06:EF:81:5D:74:59:00:D6:FF:8B:FC` |

The same three fingerprints are pinned in `release.yml` (step "check the signatures"), so a release signed with any other keystore fails. This page and `release.yml` are the only places that list them (the README links here); keep the two in step.

Losing the keystore means no further update can install over an installed copy: users would have to uninstall first. Keep the file and its password backed up, apart from each other.

## GitHub secrets

The `android arm64` job reads two repository secrets:

- `ANDROID_KEYSTORE_BASE64`: the keystore file, base64 on one line (`base64 -w0 topcontrol-release.p12`).
- `ANDROID_KEYSTORE_PASSWORD`: the store password.

The alias names are fixed in `android/scripts/sign-release-apk.sh`, not secrets. To set the secrets without the values landing in shell history or argv:

```
base64 -w0 topcontrol-release.p12 | gh secret set ANDROID_KEYSTORE_BASE64 -R maldis018/topcontrol
gh secret set ANDROID_KEYSTORE_PASSWORD -R maldis018/topcontrol   # prompts for the value
```

The job decodes the keystore into a private directory under `$RUNNER_TEMP`, passes the password to apksigner only through its environment, and deletes the directory when the signing script exits (and again in an `always()` step). A tag build fails if either secret is missing, so no unsigned APK is ever attached to a release; a manual run (workflow_dispatch) without them builds the APK, warns, and stages nothing.

## What the release job does

1. `./gradlew assembleRelease`: the release build, with `libtopctl_android.so` built by cargo-ndk in release mode for arm64-v8a, the same ABI as debug builds. Gradle writes `app-release-unsigned.apk`; it has no signing config. On a tag, `check-apk-version.sh` then fails the job unless the APK's versionName and versionCode match the tag (see Versions).
2. `sign-release-apk.sh`, with apksigner and zipalign from build-tools 37.0.0 (the first with v3.2) on JDK 25 (apksigner 37 needs JDK 24 or later for ML-DSA, and fails on JDK 21):
   - `zipalign -P 16 -f 4` (uncompressed native libraries on 16 KB pages);
   - `apksigner rotate` twice, making the lineages `topcontrol` to `topcontrol-hybrid-rsa` and `topcontrol` to `topcontrol-hybrid-mldsa`, with `topcontrol` keeping the rollback capability;
   - `apksigner sign`: v2 and v3 by `topcontrol`, and a v3.2 hybrid block with `topcontrol-hybrid-rsa` as the classical signer and `topcontrol-hybrid-mldsa` as the PQC signer, each with its lineage. v1 and v4 are off. `--alignment-preserved true` keeps apksigner from re-padding the entries, so the signed APK is Gradle's output plus a signing block, byte for byte: F-Droid needs that to publish it (see F-Droid). `test-release-signing.sh` checks it.
3. `check-apk-signature.sh` fails the job unless the APK is zipaligned, verifies from API 24 up, has v2 and v3 signed by `topcontrol` alone, and has a v3.2 block whose signers are the two pinned hybrid keys with the lineage [`topcontrol`, that key] and rollback kept.
4. The APK is staged as `topcontrol-android-aarch64.apk`, and the release job gives it a `.sha256` file and both minisign signatures (`.minisig`, `.minisig2`) like every other asset.

The lineages are made from the keystore on every release instead of being committed. They hold no secret, but this keeps the repository free of files that must match a keystore, and since `topcontrol` signs them with deterministic RSA (PKCS#1 v1.5) signatures, every release carries the same lineage.

### Rollback

source.android.com recommends that the hybrid lineage give the old key the rollback capability during the initial rollout, and the lineages here do. It matters for the fallback below: without it, a later release signed only by `topcontrol` wouldn't install over a hybrid build on Android 17. The cost (per the community notes on v3.2): while `topcontrol` keeps rollback, it alone can sign an update that Android 17 accepts, so the post-quantum key doesn't yet protect updates. Once hybrid releases have proven themselves, drop it: change `--set-rollback true` to `false` in `sign-release-apk.sh` and `rollback true` to `rollback false` in `check-apk-signature.sh`'s two hybrid checks, and swap `test-release-signing.sh`'s lineage cases to match (its signed APKs are expected to keep rollback, and its "lineages without rollback fail" case would then be the passing one).

### Baseline-only fallback

If hybrid signing breaks (a build-tools or platform change), set `ANDROID_HYBRID_SIGNING: "false"` in `release.yml`'s `env`. The job then signs with `topcontrol` only (v2 and v3) and checks for that. As long as rollback is kept (above), that APK still installs over a hybrid one.

### Signing locally

With build-tools 37.0.0 and JDK 24 or later on `PATH`:

```
export ANDROID_HOME=~/Android/Sdk
export ANDROID_KEYSTORE_BASE64=$(base64 -w0 topcontrol-release.p12)
read -rs ANDROID_KEYSTORE_PASSWORD && export ANDROID_KEYSTORE_PASSWORD
android/scripts/sign-release-apk.sh android/app/build/outputs/apk/release/app-release-unsigned.apk topcontrol.apk
android/scripts/check-apk-signature.sh --baseline 72:FA:E2:3C:... --hybrid-classical F1:FC:B8:E8:... --hybrid-pqc 62:A5:A2:DD:... topcontrol.apk
```

(Use the full fingerprints from the table.) `android/scripts/test-release-signing.sh APK` runs the scripts' tests with throwaway keys; CI builds the release APK on every pull request and runs it against that.

## Versions

The app's versionName is the workspace version in `Cargo.toml` (the one the desktop build checks against the tag), and its versionCode is X*10000 + Y*100 + Z for version X.Y.Z, so 0.6.0 is 600. Every release raises the workspace version, so every release raises versionCode, which Android needs to install it as an update. The scheme only rises while the minor and patch numbers stay below 100: `check-apk-version.sh` fails a tag build otherwise (and CI checks the scheme on every pull request), and the workspace version must be plain X.Y.Z (no pre-release suffix) or the Gradle build fails.

versionCode is written out as a number (`versionCode = 600`) in `android/app/build.gradle.kts`, because F-Droid's update checker reads it from that line (see F-Droid below) and can't work it out from `Cargo.toml`. So a release bumps two things: the workspace version in `Cargo.toml` and that number. Every Gradle build fails until they agree, with a message naming the number to set (`Version 0.6.0 in Cargo.toml needs versionCode = 600 in android/app/build.gradle.kts (it is 500)`), so a forgotten bump fails CI on the pull request, not the release. `android/scripts/test-gradle-build.sh` tests that check. Add the release's F-Droid changelog, `fastlane/metadata/android/en-US/changelogs/<versionCode>.txt` (500 characters at most), in the same change.

## F-Droid

The app is meant for F-Droid's main catalog (planned, not yet submitted). F-Droid builds it from the release tag on its own build server; nothing in this repository uploads anything. The pieces:

- `android/fdroid/dev.aldis.topcontrol.yml`: a draft of the fdroiddata recipe, to copy into a fork of https://gitlab.com/fdroid/fdroiddata as `metadata/dev.aldis.topcontrol.yml`. It installs Debian's `rustup` package and a C compiler for build scripts, the Rust release named by the workspace `rust-version`, cargo-ndk 4.1.2 and the cargo-about version in `build.gradle.kts`, then runs `assembleRelease` in `android/app` like CI. Auto update reads versionCode from `build.gradle.kts` and versionName from the tag (`v0.6.0` gives 0.6.0). If cargo-ndk's pinned version or the NDK changes in the workflows, change the recipe's in step (in the fdroiddata merge request for that release).
- `android/fdroid/MERGE_REQUEST.md`: the merge request text and the steps before submitting.
- `fastlane/metadata/android/en-US/`: the store listing F-Droid reads from each tag (title, short and full description, icon, changelogs, screenshots).

F-Droid signs its builds with its own key, not `topcontrol`. Android only installs an update signed by the installed copy's key, so an F-Droid install and a GitHub install can't update each other: switching means uninstalling first, which loses the app's saved volume limits. Users should pick one source and stick to it.

The release build is reproducible across build directories: the native library is built with the checkout and CARGO_HOME remapped to fixed paths (`CargoNdkTask` in `build.gradle.kts`), and two builds of one commit in different directories with different CARGO_HOMEs gave byte-identical unsigned APKs, with Gradle on JDK 27 for one and on both 17 and 27 for the other (2026-12-10, Rust 1.100.1). It needs the same Rust release, NDK and Gradle dependencies on both sides. A dry run of `fdroid build` in F-Droid's buildserver container built the app from a test tag, and its APK differed from a local build of the same commit only in the ART startup profile (`assets/dexopt/baseline.prof` and `.profm`), a known source of differences. F-Droid could then publish the GitHub-signed APK instead of signing its own ("reproducible builds" with `Binaries` and `AllowedAPKSigningKeys` in the recipe); whether its tooling accepts the v3.2 hybrid block, and whether GitHub's runner and F-Droid's server produce the same bytes, is untested. `android/fdroid/MERGE_REQUEST.md` has the details; the draft recipe leaves it out, so F-Droid signs.

## Rotation

- **The store password.** `keytool -storepasswd -keystore topcontrol-release.p12 -storetype PKCS12` changes it (and with it every key's password). Update `ANDROID_KEYSTORE_PASSWORD` and `ANDROID_KEYSTORE_BASE64` (the file changed) and the backups. The keys and fingerprints stay the same.
- **A key: not supported by the scripts yet.** Android accepts an update only from the installed APK's signer or a signer its lineage vouches for, so a new key always needs a lineage from the key it replaces; renaming an alias and updating the pins would produce an APK that verifies and passes the check but that no installed copy accepts as an update. The scripts can't rotate today: `sign-release-apk.sh` signs v2 and v3 with `topcontrol` and no lineage, makes only the two-entry hybrid lineages [`topcontrol`, hybrid key] in a temp dir on each run (no lineage file is kept; `apksigner lineage --in` can read a v3 lineage back from a signed APK, but not a v3.2 one), and `check-apk-signature.sh` accepts only those. Rotating needs code changes first:
  - the new key in the keystore (`keytool -genkeypair`, same store password) and a lineage from the old key (`apksigner rotate --old-signer <old key> --new-signer <new key>`, kept for later rotations);
  - for the baseline, `sign-release-apk.sh` signing v3 with the new key and `--lineage`, and the hybrid lineages extended from it; for the hybrid pair, per source.android.com, both hybrid keys must take part in any change, and moving back to a single signer needs both hybrid keys in the new lineage;
  - `check-apk-signature.sh` accepting the longer lineages, and `test-release-signing.sh` (which makes its throwaway keystore with the same alias names and checks the same lineages) updated with it;
  - the alias names in `sign-release-apk.sh`, the pinned fingerprints in `release.yml` and this page, and both secrets.

  Rotating `topcontrol` also changes the fingerprint registered with Google (below). Test the rotated APK as an update over the current release on a phone before tagging.

## Google Android developer verification

Google is rolling out developer verification for apps installed outside the Play Store. Once it's enforced for sideloaded installs, register package `dev.aldis.topcontrol` with the baseline key's SHA-256 fingerprint (`topcontrol`, above) in the Android Developer Console. Installs over adb are exempt. Until then, or if it isn't registered, users can install through Android's one-time "advanced flow" for unverified apps.
