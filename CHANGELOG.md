# Changelog

All notable changes to Top Control. Versions follow [Semantic Versioning](https://semver.org); until 1.0, a minor version may break the CLI's JSON output or the app's settings file.

## Unreleased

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
