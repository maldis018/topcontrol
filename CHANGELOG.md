# Changelog

All notable changes to Top Control. Versions follow [Semantic Versioning](https://semver.org); until 1.0, a minor version may break the CLI's JSON output or the app's settings file.

## v0.7.0 (not yet released)

### CLI (`topctl`)

- `firmware check` and `firmware list`: compare the DAC's firmware with Topping's published releases, with release notes. Read-only; requests carry only the model code and version.
- `firmware update`: downloads a release (or takes `--file`), verifies its size, MD5 and image layout, checks the DAC is in UAC2 mode and is the same unit over HID and USB, asks for a typed confirmation, and flashes it over USB DFU with Topping's own sequence. It refuses while the Top Control app or another USB program is using the DAC, or when the kernel log shows the DAC is stuck, and explains recovery for each way a flash can fail. Linux; macOS untested; Windows refuses (TOPPING's driver owns the DFU interface). `--dry-run` sends nothing. The summary warns when Topping marks a release as resetting the DAC's settings. There is no firmware backup. See docs/firmware.md.
- Knows the official images up to V1.73 (2026-12-10) by MD5, for `--file` when Topping's catalog can't be reached.
- Only the new `topctl-firmware` crate can send USB control requests; the HID path and its deny list are unchanged. Building without the default `firmware` feature leaves it out.

## v0.6.0 (not yet released)

The Android app, the volume jump limit as a setting, the desktop accent color and a fixed app icon.

### Android app (Top Control for Android)

- A sideloadable app for the E50 II on Android 10 or later (arm64), tested on a OnePlus 15 with Android 17. Jetpack Compose with Material 3, dynamic color and dark mode.
- Status, volume (slider, steps, and a saved floor and ceiling the app never goes past), mute, standby, input, output and PEQ preset. Every write goes through the same guards as the desktop (`topctl-device` through UniFFI); the app does the USB I/O and never touches the DFU or media-key interfaces.
- Volume keys step the DAC by 0.5 dB while media plays through the E50 II, in the foreground, in the background and with the screen off (a `connectedDevice` foreground service with a media session). They follow the media route: with media on Bluetooth or elsewhere, they move that volume as usual.
- Media volume is held at its maximum on the E50 II, after first lowering the DAC by the same amount so nothing gets louder.
- The 6 dB volume jump limit is a setting on the Volume limits screen, as on the desktop: 1 to 30 dB, or off after a confirmation dialog; on at 6 dB by default.
- An About screen with help, the known gaps and the open-source licenses of everything the app ships.
- The release APK is shrunk and optimized with R8 (about 3.7 MB instead of 25.7 MB), with keep rules for what JNA and the UniFFI bindings reach from native code, checked in CI against the APK's dex (`android/scripts/check-r8-jna.py`). It has no ART baseline profile: that was the one part of the APK F-Droid's build server didn't reproduce, and R8 makes up for the slower first start.
- Release APK (`topcontrol-android-aarch64.apk`) built on every tag with Rust in release mode, signed with the release key (v2 and v3) plus an APK Signature Scheme v3.2 hybrid signature (RSA and ML-DSA-87) for Android 17 and later, checked against the pinned key fingerprints in CI, and attached to the release with a `.sha256` and both minisign signatures. Its versionName is the workspace version and its versionCode (X*10000 + Y*100 + Z) rises with every release; a tag build fails if the APK doesn't match the tag. See docs/android-release.md.
- Buildable by F-Droid from a release tag (planned for the main catalog, not yet submitted): a store listing in `fastlane/metadata/android/en-US/`, a draft fdroiddata recipe and merge request text in `android/fdroid/`, and a reproducible release build (the native library's source paths are remapped, and the APK is signed without re-padding its entries). F-Droid is to publish the GitHub release's APK, signed with the release key, once its own build of the tag matches it byte for byte, so F-Droid and GitHub installs update each other. The release APK's Rust toolchain is pinned to one exact release (`rustToolchain` in `android/app/build.gradle.kts`) for that. versionCode is now written out in `android/app/build.gradle.kts` for F-Droid's update checker, so a release bumps it along with the workspace version; the build fails, naming the number, until they agree.

Known limitations: while the music app is on screen the volume keys change media volume; OEM Quick Settings sliders move media volume; OxygenOS only lets the app change media volume while it's focused; the media session reports PLAYING although it plays nothing (a workaround); the first press after 30 s idle is slower. The first release-signed APK won't install over a debug build: uninstall that once.

### Desktop app

- The 6 dB volume jump limit is now a setting (Settings, Volume safety): any number from 1 to 30 dB, or off after a confirmation (the system alert on macOS and Windows). On at 6 dB by default and for existing settings files; the ceiling still applies when it's off. The CLI keeps its fixed 6 dB limit.
- The app follows the desktop's accent color, live, on Linux (XDG portal), macOS and Windows, for the level, the slider handle, the floor-to-ceiling band and the ceiling marker. With no accent reported the colors stay as before. The volume-outside-the-markers warning turns red instead of amber when the accent is close to amber, and gains shape cues (an outlined square handle, a thicker ruler line and a warning sign on the dB reading). See docs/accent-color.md.
- The main window opens tall enough to show everything without scrolling, and the settings window fits its content, both capped at the screen's height (less room for a panel and the title bar) and at 1000 px. This sets only the first size: a window size you already saved is kept.
- DAC mode has its own main-window layout: "DAC mode" and "Fixed, full-level output" replace the volume reading, ruler and slider, which showed the stored preamp volume as if it were live. Mute and Standby stay, and a "Switch to preamp (<stored volume>)" button goes back to preamp mode, which is always quieter. The tray tooltip says "DAC mode (fixed level)" instead of a volume.
- Switching to DAC mode or the high output level while unmuted now mutes the DAC first, then switches, with a banner saying so, instead of refusing until you mute. The CLI still refuses without `--allow-jump`.
- In DAC mode, volume keys, scroll and arrow keys no longer show a red "volume is fixed" error: the subtitle says "Volume is fixed in DAC mode" for 5 seconds instead.
- The OS-volume hold (Linux) in DAC mode: the DAC's level can't be lowered there, so the hold puts the OS volume back to 100% only while the DAC is muted (switching to DAC mode mutes it, so that's usually right away). Unmuted, it shows a notice saying so instead of the red "couldn't lower the DAC" error, which also came up at every start, before the app knew the DAC was in DAC mode. The hold now checks again when the DAC connects, mutes or changes mode. A new sub-option, "In DAC mode, the volume keys set the OS volume", gives the keys back to Plasma and pauses the hold while in DAC mode (off by default; the OS volume is digital, so playback is then not bit-perfect). Back in preamp mode the DAC is lowered first, then the OS volume goes back to 100%.
- The settings window shows the commit the app was built from, as "Top Control v0.6.0 (<7-character sha>)". `--version` still prints the bare version.

### Changed

- Sample-rate code 16 (49.152 MHz, 1024 x 48 kHz) now reads "DSD1024 (48 kHz)" instead of "DSD2048", in the CLI's status lines and JSON `sample_rate` value and in both apps. Allowed before 1.0 under the policy above.

### Fixed

- The app icon no longer has a light border around it, on any platform (window, Linux menus and panels, macOS Dock and Finder).
- macOS app icon: Finder no longer shows a garbled icon at small sizes (list view). The 16 and 32 px sizes are now stored as ARGB, as Apple's `iconutil` writes them.
- `packaging/make-icons.py` (formerly `packaging/macos/make-icns.py`) now builds the Linux PNGs as well as `AppIcon.icns`, and runs with `uv` alone (resvg and Pillow) instead of ImageMagick.

## v0.5.0 (2026-12-07)

The first release: a CLI (Linux, macOS and Windows) and a desktop app (Linux and Windows, plus a macOS preview) for TOPPING DACs, tested with the E50 II on firmware 1.69.

### CLI (`topctl`)

- Discovery and status: `list`, `info`, `status` (with `--json`), `get`, `watch`, and allow-listed raw reads (`raw read`, `raw listen`).
- Writes, each validated against a fresh settings read and confirmed by the device's echo and a readback: volume, power (standby), mute, PEQ preset, input, output, PCM and DSD filter, brightness, balance, polarity, preamp or DAC mode, output level, auto power-off and dim timeout. `--dry-run` prints the frame instead.
- Safety guards shared with the app: a deny list with no override (reset, USB mode, pairing, DAC scenes, front-panel lock), no more than 6 dB louder per step, mute required before DAC mode or the high output level. No DFU or USB control requests.
- One HID backend everywhere: hidapi. Linux uses hidapi's pure-Rust backend over `/dev/hidraw` (no C, no libudev, no libusb). Opening the control channel checks its report descriptor byte for byte and refuses a mismatch on every platform: on Linux and macOS against the device's own bytes, on Windows against hidapi's rebuild of them, read from a real E50 II (see docs/platforms.md).
- Install script for Linux with bash completion and a man page.

### Desktop app (Top Control, Linux)

- Main window with volume (ceiling and floor markers on a full-range ruler), mute, standby, input, output, PEQ, filters, balance, polarity, brightness and app-side scenes. Follows light and dark mode and scales on HiDPI screens.
- Tray icon (StatusNotifierItem) with state, tooltip, scroll for volume, middle click to mute and a menu.
- Tray on macOS (menu bar, monochrome template icon) and Windows (notification area) with the same state icons, tooltip and menu as on Linux, but no scroll for volume or middle click to mute (tray-icon reports neither). Closing the window hides it to the tray there too, and `--hidden` starts in the tray.
- Volume keys drive the DAC while it is the default output (KDE Plasma, via KGlobalAccel), and are handed back to Plasma on quit, on signals, on panic and at the next start after a crash.
- Optional OS-volume hold at 100%, which always lowers the DAC first so the level never jumps.
- Reconnects after unplugging, standby and resume; one running copy (D-Bus `dev.aldis.topcontrol` on Linux, a lock file and socket on macOS, a lock file and loopback port on Windows); a second launch shows the running copy's window.
- Every DAC write the app makes is logged at the default level. The window size is saved as it changes, and SIGINT, SIGTERM and SIGHUP quit through the normal shutdown.
- Start at login, on by default (XDG autostart entry).
- Start at login on macOS (a LaunchAgent in `~/Library/LaunchAgents`) and Windows (an `HKCU\...\Run` value) as well, on by default. A login start stays in the tray there too.
- Automatic updates from GitHub Releases, on by default: checked at startup and daily, installed in place and restarted. An update is installed only when it carries two valid signatures, both with a trusted comment naming that release and asset: minisign Ed25519 (key ID `5FA5F4B3B6B801B5`) and minisign 2.0 SLH-DSA-SHA2-128s, which is post-quantum (key ID `B8001DA74845F7CB`). A flaw in either scheme or implementation alone isn't enough to forge an update. Both public keys are in the README. No telemetry.
- Release binaries come with a `.sha256` file, a `.minisig` (Ed25519) and a `.minisig2` (SLH-DSA) signature; a tagged release build fails if it can't make both.
- Releases also carry the app for macOS (`topcontrol-macos-aarch64.app.zip`, a zip of `Top Control.app`) and Windows (`topcontrol-windows-x86_64.exe`, which opens no console window and logs to `%LOCALAPPDATA%\topcontrol\topcontrol.log`), signed and checksummed the same way, and automatic updates work there too. macOS replaces the whole app bundle after checking its code signature and version, then relaunches it; Windows renames the running `.exe` aside to `<name>.old`, starts the new one and deletes the `.old` file at the next start.

### Building

- Needs Rust 1.100 or newer (the workspace `rust-version`, which tracks current stable).

### Known limitations

- The CLI was tested on an E50 II on Linux, on Windows (10.0.26300) and on macOS (Apple silicon), the last two on 2026-12-07.
- The desktop app is developed and tested on Linux (KDE Plasma 6 on Wayland). On macOS and Windows it has no volume keys and no OS-volume hold yet; both need their own volume-key and audio code. The macOS app is a preview, tested on Apple silicon at the display's 1x scale (Retina 2x untested); its tray, start at login and updates haven't been tested on a Mac yet, and its Dock icon stays while the window is hidden in the menu bar (winit sets the activation policy only at startup). The Windows app was tested on hardware (2026-12-07). Signing out of Windows ends it without its normal shutdown, so settings changed since it started may not be saved; quit it from the tray first.
- Automatic updates on macOS and Windows are tested only in CI (the bundle swap and the rename-aside against temporary files, the zip round trip and the Windows `--version` check), not yet end to end against a real release.
- The Windows app is unsigned (no code-signing certificate), so SmartScreen warns on first run. The macOS release is Developer ID signed (Max Aldis, team 63N2FKR9M9) and notarized; a bundle you build yourself with `make-app.sh` is ad-hoc signed, so macOS may ask again for permissions after each rebuild.
- A real system suspend and resume is untested; a simulated one (a 12-second gap with no session) reconnects correctly.
- Once, pressing the mute key twice sent nothing on the second press. It couldn't be reproduced in six more tries; toggles now re-read the settings once when a write finds the value already set.
- The settings snapshot field `eq_config_index` appears to be the last PEQ preset selected (0 to 2), kept when PEQ is switched off. That is from one test on 2026-12-06 (see docs/protocol-findings.md); the field is reported as is and nothing depends on it.
- Tested only with the E50 II on firmware 1.69. Other TOPPING models may differ.
