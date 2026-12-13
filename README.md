# Top Control

An unofficial command-line tool (`topctl`) and desktop app (Top Control) for TOPPING DACs. Both talk to the DAC's HID control channel directly through hidapi (pure Rust over `/dev/hidraw` on Linux), replacing TOPPING's web control page with something local, scriptable and always in the tray.

![The Top Control main window](docs/images/main-window.png)

Status: v0.5.0, the first release. See [CHANGELOG.md](CHANGELOG.md) for what's in it and the known limitations.

## Supported hardware

Top Control is built for TOPPING DACs that use this HID control protocol, but so far it has been **tested only with the TOPPING E50 II** (USB `152a:8750`) **on firmware 1.69**. The `0x71xx` settings protocol it uses needs MCU firmware 1.52 or newer. Other models and firmware versions may work, partly work or be refused; reports are welcome.

## Platforms

| | CLI (`topctl`) | Desktop app (Top Control) |
|---|---|---|
| Linux | tested on hardware (hidapi's pure-Rust backend over `/dev/hidraw`) | tested on KDE Plasma 6 (Wayland) |
| macOS | tested on hardware (Apple silicon; hidapi over IOKit, shared open) | preview: window and DAC control tested on hardware; menu bar tray, start at login and updates not yet tested on a Mac; no volume keys ([below](#desktop-app-on-macos-preview)) |
| Windows | tested on hardware (Windows 10.0.26300; hidapi) | tested on hardware: window, DAC control, tray, start at login and the update check; no volume keys ([below](#desktop-app-on-windows)) |

Details, including how each platform handles report IDs and the report-descriptor check, are in [docs/platforms.md](docs/platforms.md).

There is also an Android app (sideloaded, arm64), tested on a OnePlus 15 with Android 17; see [Android app](#android-app) below.

## Install

Release binaries for each tag are on the [Releases page](https://github.com/maldis018/topcontrol/releases), each with a `.sha256` file and two signatures from two release keys: `.minisig` (Ed25519) and `.minisig2` (SLH-DSA-SHA2-128s, post-quantum). The app's updater requires both. To check a download by hand with [minisign](https://jedisct1.github.io/minisign/):

```
# Ed25519, key ID 5FA5F4B3B6B801B5 (any minisign version)
minisign -Vm topcontrol-linux-x86_64 -P RWS1Abi2s/SlXxj/a6ACmFacLTtn4cqWzujgVgZyvtX5Za+VaHReRQnq

# SLH-DSA, key ID B8001DA74845F7CB (minisign 2.0 or newer)
minisign -Vm topcontrol-linux-x86_64 -x topcontrol-linux-x86_64.minisig2 -P U0zL90VIpx0AuG1yicHeXKhC8N0vsUBhj10A5i9r/mYpp1bKsnlHsVZ9
```

Each signature's trusted comment names the tag and the file, for example `v0.5.0 topcontrol-linux-x86_64`. `SHA256SUMS` is signed the same way. The desktop app's assets are `topcontrol-linux-x86_64`, `topcontrol-macos-aarch64.app.zip` (a zip of `Top Control.app`) and `topcontrol-windows-x86_64.exe`; its updater installs the one for its platform. The Android app is `topcontrol-android-aarch64.apk`. To build from source you need a Rust toolchain, 1.100 or newer, from [rustup](https://rustup.rs).

### CLI on Linux

```
scripts/install.sh
```

Builds a release binary and installs it to `~/.local/bin/topctl`, with bash completion in `~/.local/share/bash-completion/completions/` and the man page in `~/.local/share/man/man1/`. Re-run it to upgrade. `topctl completions <shell>` and `topctl man` print them for other shells or locations.

The hidraw node must be readable and writable by you. On many distributions it already is for the logged-in user; otherwise add a udev rule with `TAG+="uaccess"` for `152a:8750`. `topctl firmware update` also needs the USB device node; [`scripts/udev/70-topping-e50ii.rules`](scripts/udev/70-topping-e50ii.rules) covers both. No C library, libudev or libusb is needed.

### Desktop app on Linux

```
scripts/install-gui.sh
```

Builds the app and installs it for the current user: the binary to `~/.local/bin/topcontrol`, the desktop entry and icons under `~/.local/share`. Re-run it to upgrade. Building needs the fontconfig development package (`fontconfig-devel` on Fedora, `libfontconfig1-dev` on Debian and Ubuntu).

Start it from the app menu. It lives in the tray; closing the window hides it, and Quit is in the tray menu. On its first run it adds itself to your login items (Settings, "Start at login (in the tray)") and checks for updates daily (Settings, "Install updates automatically"); both can be turned off. An update is installed only if both its signatures, Ed25519 and SLH-DSA, check out against the release keys built into the app (see Install above); then the app restarts itself. A newer release replaces the binary this script built with the release build (`topcontrol-linux-x86_64`), so turn automatic updates off to keep running your own build.

### CLI on Windows

Install the Visual Studio Build Tools ("Desktop development with C++"; hidapi's C source is compiled with MSVC), then:

```
cargo install --path crates/topctl
```

No extra driver should be needed: the HID interfaces use the built-in Windows HID driver, which ordinary users can open.

### CLI on macOS

Install the Xcode command line tools (`xcode-select --install`), then:

```
cargo install --path crates/topctl
```

The release binary is built for Apple silicon. A downloaded binary is quarantined; clear that with `xattr -d com.apple.quarantine topctl-macos-aarch64`, or build it yourself. If macOS asks for Input Monitoring permission for your terminal, allow it.

### Desktop app on macOS (preview)

Tested on an E50 II (firmware 1.69) on Apple silicon: the window connects, follows the DAC, writes settings and reconnects after an unplug or standby. It has a menu bar (tray) icon, and closing the window hides it there; Quit is in the menu. Like on Linux, it adds itself to your login items on its first run (a LaunchAgent; Settings, "Start at login (in the tray)") and then starts in the menu bar, and it updates itself (below). These three haven't been tested on a Mac yet. There are no volume keys on macOS. Build it as an app bundle, so it gets its own Dock icon and name:

```
packaging/macos/make-app.sh
open "target/release/Top Control.app"
```

A bundle you build yourself is ad-hoc signed, not notarized, so macOS may ask again for permissions after each rebuild (set `TOPCONTROL_SIGN_IDENTITY` to a Developer ID identity to sign it properly; `packaging/macos/notarize.sh` notarizes it). Copy it to `/Applications` to keep it: the bundle `make-app.sh` leaves in `target/release/` counts as a development build, so it adds no login item and doesn't update itself. Run without the bundle (`cargo run -p topcontrol`), the Dock shows a generic icon.

Or download `topcontrol-macos-aarch64.app.zip` from the Releases page, unzip it and move `Top Control.app` to `/Applications` (or `~/Applications`). Release builds are signed with a Developer ID (Max Aldis, team 63N2FKR9M9) and notarized by Apple, so Gatekeeper opens them without warnings; move the app out of Downloads before opening it, or macOS runs it from a read-only copy. Updates (Settings, "Install updates automatically") replace the whole bundle: the new one is checked (both minisign signatures, `codesign --verify --strict`, the same Developer ID team as the running app, its version), swapped in and relaunched. That needs the folder holding the app to be writable by you, and the app to be opened from there (macOS runs a quarantined app from a read-only copy). Permissions stay granted across updates, since every release carries the same Developer ID.

### Desktop app on Windows

Download `topcontrol-windows-x86_64.exe` from the Releases page and put it in a folder you can write to, such as `%LOCALAPPDATA%\Programs\Top Control`, so it can update itself; in a folder you can't write to (such as `Program Files`) it only says an update is available. It is not code-signed, so SmartScreen warns on first start. It lives in the notification area: left click shows or hides the window, right click opens the menu (with Quit), and closing the window hides it there. On its first run it adds itself to your login items (the `Top Control` value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`; Settings, "Start at login (in the tray)") and then starts in the tray. Starting it again while it runs shows the running copy's window. There are no volume keys on Windows. It opens no console window; its log is `%LOCALAPPDATA%\topcontrol\topcontrol.log` (the run before is `topcontrol.old.log`). An update renames the running `.exe` to `<name>.old`, puts the new one in its place, starts it and quits; the new copy deletes the `.old` file. Tested on an E50 II on Windows 10.0.26300 (2026-12-07).

### Android app

An app for the E50 II on Android 10 or later (arm64), tested on a OnePlus 15 with Android 17. It shows the DAC's status and controls volume (with your floor and ceiling), mute, standby, input, output and PEQ preset over USB, and while media plays through the E50 II the phone's volume keys step the DAC by 0.5 dB, also in the background and with the screen off. The About screen lists the open-source licenses of everything the app ships.

It isn't on Google Play. An F-Droid release is planned; the build recipe and store listing are in [android/fdroid](android/fdroid) and [fastlane](fastlane/metadata/android/en-US). F-Droid is to ship the same APK as the GitHub release, signed with the same key (it builds the tag itself and publishes ours only if the two match byte for byte), so an F-Droid install and a GitHub install update each other. To install it from GitHub:

1. Download `topcontrol-android-aarch64.apk` from the [Releases page](https://github.com/maldis018/topcontrol/releases). To check it, verify its minisign signatures like any other asset (see Install above), for example `minisign -Vm topcontrol-android-aarch64.apk -P RWS1Abi2s/SlXxj/a6ACmFacLTtn4cqWzujgVgZyvtX5Za+VaHReRQnq`.
2. Open it on the phone and allow your browser or file manager to install unknown apps when Android asks.
3. Plug in the E50 II and allow Top Control to access it.

The APK is signed with the project's release key, plus a post-quantum APK Signature Scheme v3.2 hybrid signature that Android 17 and later check; the keys' fingerprints are in [docs/android-release.md](docs/android-release.md) (`apksigner verify --print-certs` shows the release key's). Each release raises the app's versionCode, so a newer release installs over an older one. The first release-signed APK won't install over a debug build you built yourself or got from CI, since those are signed with a different key: uninstall the debug build once first (that resets the app's saved volume limits).

Known gaps (also in the app's help, Volume keys on the About screen):

- While the music app is on screen, the volume keys change Android's media volume, not the DAC (an Android 15 rule).
- OEM Quick Settings volume sliders move media volume, not the DAC.
- Some phones (OxygenOS on the OnePlus 15) only let an app change media volume while it's on screen and focused, so holding media volume at its maximum after a plug-in in the background waits until the app is opened.
- To get the volume keys in the background, the app's media session reports PLAYING although it plays nothing. That is a workaround and could break in a future Android release.
- The first key press after 30 s idle is slower, because the app reconnects to the DAC first.

## The desktop app

- **Main window:** volume with a full-range ruler whose two markers set a ceiling (a hard limit for every change the app makes) and a floor, mute, standby, input, output, PEQ preset, PCM and DSD filter, balance, polarity, display brightness, and app-side scenes.
- **Tray:** the icon shows normal, muted, standby or disconnected, and the menu has the everyday controls. On Linux, left click shows or hides the window, scrolling changes the volume and middle click mutes. On macOS (menu bar) a click opens the menu; on Windows (notification area) left click shows or hides the window.
- **Volume keys:** while the DAC is the default output, the keyboard's volume keys step the DAC instead of the OS volume (KDE Plasma).
- **Settings:** preamp or DAC mode, output level, auto power-off, dim timeout, the volume-key step and holding the OS volume at 100% (both Linux only), start at login and automatic updates.

![The Settings window](docs/images/settings-window.png)

How it works and why: [docs/gui-design.md](docs/gui-design.md).

## The CLI

```
topctl list                  # DAC HID interfaces (no device I/O)
topctl info                  # firmware versions, serial, sample rate
topctl status [--json]       # all decoded settings
topctl get volume.db         # one field, dotted path into the JSON
topctl watch [--poll 2]      # live changes; --poll also re-reads settings
topctl raw read 710c         # one allow-listed read, print replies
topctl raw listen 5          # every frame for 5 s (--passive sends nothing)
topctl firmware check        # read-only: compare with Topping's latest release
topctl firmware update       # download, verify and flash (docs/firmware.md)
```

Global flags: `--device PATH` (a `node` from `topctl list`: `/dev/hidrawN` on Linux, a hidapi path on Windows and macOS), `--serial`, `--json`, `-v` / `-vv` (every TX/RX frame in hex), `--timeout SECS`.

Exit codes: 0 ok, 1 other error, 2 device not found, 3 protocol timeout, 4 write refused by a safety rule, rejected by the device or unverified, 64 usage (including refused commands).

Changing settings (no argument prints the current value):

```
topctl volume set -20 | volume up [dB] | volume down [dB] | volume raw N
topctl power [on|off|toggle]          # off = standby; the DAC stays reachable
topctl mute [on|off|toggle]
topctl peq [off|1|2|3]                # PEQ preset EQ1 to EQ3
topctl input [usb|optical|coaxial|bluetooth]
topctl output [rca|trs|both]
topctl filter pcm [0-5] | filter dsd [0-1]   # raw 0 = F-1; status shows the names
topctl brightness [1-3]
topctl balance [-9.5..9.5]
topctl polarity [normal|reverse]
topctl mode [preamp|dac]
topctl level [low|high]
topctl auto-off [0|1|5|10]          # minutes, 0 = never
topctl dim [0|5|10|30|60]           # seconds, 0 = never
```

Each write is validated against a fresh settings read (ranges and the device's option masks), sent, then confirmed by the device's echo and a readback. `--dry-run` validates and prints the frame without sending it.

### JSON output

`--json` field names are a stable interface (checked by `json_field_names_are_stable` in `crates/topctl-proto/tests/golden.rs`). Renaming or removing a field is a breaking change.

## Safety

- Commands that could reset the device, change USB mode, clear pairing, save scenes or disable the front panel are on a deny list. There is no way to send them, and no override.
- `raw` subcommands only read.
- USB control requests (DFU) are only possible in `topctl firmware update`, after checks and a typed confirmation; nothing else can reach USB, and the deny list does not change for it. The desktop and Android apps never send them. Builds of `topctl` without the default `firmware` feature cannot send them at all. See [docs/firmware.md](docs/firmware.md).
- A volume increase of more than 6 dB in one step is refused, even when muted, because any volume write unmutes the DAC (the app caps the step instead). In the desktop and Android apps the number is a setting (1 to 30 dB: Settings, Volume safety on the desktop; Volume limits on Android), and the limit can be turned off after a confirmation; the ceiling still applies either way. The CLI always uses 6 dB. Switching to DAC mode (fixed full-level output) or the high output level needs the DAC muted. The CLI refuses either switch while unmuted unless `--allow-jump` is given, which also lifts its 6 dB limit. The desktop app mutes the DAC first, then switches, and says so in a banner. The Android app has no controls for these two settings. The apps never bypass these rules: the only one a user can relax is the jump limit, in settings. Volume writes are refused in DAC mode.

## Workspace

| crate | purpose |
|---|---|
| `crates/topctl-proto` | Pure protocol code, no I/O: frames, CRC, command IDs and the deny list, settings parser, unit conversions. |
| `crates/topctl-firmware` | Firmware updates: Topping's release catalog, image checks, and the USB DFU flow (nusb), with a simulated DAC for tests. The only crate that can send USB control requests. |
| `crates/topctl-device` | Discovery and the transport (hidapi on every platform except Android, where the front end supplies the USB I/O through a callback transport; with an exact report-descriptor check on the hidapi path), a replay transport for tests, the session (handshake, heartbeat, events) and the shared write guards. |
| `crates/topctl` | The CLI. |
| `crates/topcontrol` | The desktop app (Slint; a tray on every platform, plus volume keys and audio integration on Linux). |

## Building

```
cargo build --release
cargo test --workspace
cargo lint        # clippy with -D warnings (alias in .cargo/config.toml)
cargo check-all   # rustfmt --check
```

The tests use synthetic frames built in code (`topctl_proto::synthetic`), not captures from a real device.

Hardware tests are ignored by default. `TOPCTL_HW=1 cargo test -p topctl-device --test hardware -- --ignored` runs the read-only ones against a connected DAC; adding `TOPCTL_HW_WRITE=1` also toggles mute and input, restoring both afterwards.

Linux builds hidapi with its pure-Rust backend (`linux-native-basic-udev`), so the build needs no C compiler for the HID code and no libudev or libusb. The Linux hardware tests run the same hidapi code as Windows and macOS above the OS layer, but not their report-ID handling; see [docs/platforms.md](docs/platforms.md).

CI (`.github/workflows/ci.yml`) runs fmt, build, tests and clippy with `-D warnings` on Linux, Windows and macOS for every push and pull request (docs-only changes skip it), for the whole workspace including the desktop app. On Linux it also fails if the build pulls in libudev, libusb or a C hidapi. A `v*` tag runs `.github/workflows/release.yml`, which builds the release binaries and the signed Android APK, writes SHA-256 files, signs everything with both release keys and attaches it all to a draft release.

The Android app is in `android/` (Gradle; it builds `crates/topctl-android` with cargo-ndk). `./gradlew assembleDebug` there needs the Android SDK and NDK versions named in `android/app/build.gradle.kts`, rustup with the `aarch64-linux-android` target, and cargo-ndk. Release signing is described in [docs/android-release.md](docs/android-release.md).

## Credits

The desktop app is built with [Slint](https://slint.dev), used under the [Slint Royalty-free Desktop, Mobile, and Web Applications License](https://github.com/slint-ui/slint/blob/master/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md). The app's About box credits Slint as that license requires.

## License

Top Control's own code is dual-licensed under MIT or Apache-2.0, at your option. Builds of the desktop app also include Slint under its royalty-free license (see Credits).

## Disclaimer

Top Control is an unofficial project. It is not affiliated with, endorsed by or supported by TOPPING. TOPPING and E50 II are trademarks of their respective owners and are used here only to describe compatibility.

The protocol was worked out from TOPPING's web app and observed device behavior, and may be incomplete. The software is provided as-is, without warranty of any kind.
