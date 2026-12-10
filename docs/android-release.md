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

The same three fingerprints are pinned in `release.yml` (step "check the signatures"), so a release signed with any other keystore fails. Keep both lists in step.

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

1. `./gradlew assembleRelease`: the release build, with `libtopctl_android.so` built by cargo-ndk in release mode for arm64-v8a, the same ABI as debug builds. Gradle writes `app-release-unsigned.apk`; it has no signing config.
2. `sign-release-apk.sh`, with apksigner and zipalign from build-tools 37.0.0 (the first with v3.2) on JDK 25 (apksigner 37 needs JDK 24 or later for ML-DSA, and fails on JDK 21):
   - `zipalign -P 16 -f 4` (uncompressed native libraries on 16 KB pages);
   - `apksigner rotate` twice, making the lineages `topcontrol` to `topcontrol-hybrid-rsa` and `topcontrol` to `topcontrol-hybrid-mldsa`, with `topcontrol` keeping the rollback capability;
   - `apksigner sign`: v2 and v3 by `topcontrol`, and a v3.2 hybrid block with `topcontrol-hybrid-rsa` as the classical signer and `topcontrol-hybrid-mldsa` as the PQC signer, each with its lineage. v1 and v4 are off.
3. `check-apk-signature.sh` fails the job unless the APK is zipaligned, verifies from API 24 up, has v2 and v3 signed by `topcontrol` alone, and has a v3.2 block whose signers are the two pinned hybrid keys with the lineage [`topcontrol`, that key] and rollback kept.
4. The APK is staged as `topcontrol-android-aarch64.apk`, and the release job gives it a `.sha256` file and both minisign signatures (`.minisig`, `.minisig2`) like every other asset.

The lineages are made from the keystore on every release instead of being committed. They hold no secret, but this keeps the repository free of files that must match a keystore, and since `topcontrol` signs them with deterministic RSA (PKCS#1 v1.5) signatures, every release carries the same lineage.

### Rollback

source.android.com recommends that the hybrid lineage give the old key the rollback capability during the initial rollout, and the lineages here do. It matters for the fallback below: without it, a later release signed only by `topcontrol` wouldn't install over a hybrid build on Android 17. The cost (per the community notes on v3.2): while `topcontrol` keeps rollback, it alone can sign an update that Android 17 accepts, so the post-quantum key doesn't yet protect updates. Once hybrid releases have proven themselves, drop it: change `--set-rollback true` to `false` in `sign-release-apk.sh` and `rollback true` to `rollback false` in `check-apk-signature.sh`'s two hybrid checks.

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

(Use the full fingerprints from the table.) `android/scripts/test-release-signing.sh APK` runs the scripts' tests with throwaway keys; CI runs it on every pull request against the debug APK.

## Rotation

- **The store password.** `keytool -storepasswd -keystore topcontrol-release.p12 -storetype PKCS12` changes it (and with it every key's password). Update `ANDROID_KEYSTORE_PASSWORD` and `ANDROID_KEYSTORE_BASE64` (the file changed) and the backups. The keys and fingerprints stay the same.
- **A key.** Android accepts an update only from the installed APK's signer or a signer its lineage vouches for, so a new key always needs a lineage from the key it replaces; a fresh keystore alone can't sign updates. Add the new key to the keystore with `keytool -genkeypair` (same store password), extend the lineage with `apksigner rotate --in <current lineage> --old-signer <old key> --new-signer <new key>`, sign with it (v3 key rotation for the baseline; for the hybrid pair, per source.android.com, both hybrid keys must take part in any change, and moving back to a single signer needs both hybrid keys in the new lineage), then update the alias names in `sign-release-apk.sh`, the pinned fingerprints in `release.yml` and this page, and both secrets. Rotating `topcontrol` also changes the fingerprint registered with Google (below). Test the rotated APK as an update over the current release on a phone before tagging.

## Google Android developer verification

Google is rolling out developer verification for apps installed outside the Play Store. Once it's enforced for sideloaded installs, register package `dev.aldis.topcontrol` with the baseline key's SHA-256 fingerprint (`topcontrol`, above) in the Android Developer Console. Installs over adb are exempt. Until then, or if it isn't registered, users can install through Android's one-time "advanced flow" for unverified apps.
