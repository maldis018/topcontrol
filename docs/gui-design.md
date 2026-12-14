# GUI design

How Top Control, the desktop app (`crates/topcontrol`), is built and why. v0.5.0 ships it for Linux, macOS and Windows. On macOS and Windows it has the window, tray, start at login and updates, but no volume keys or OS-volume hold yet.

## Goal

A small desktop app for TOPPING DACs (built and tested with the E50 II) that replaces Topping's web page and covers everything the remote does. It runs from the tray and starts at login.

- Platforms: Linux (KDE Plasma on Wayland is the main target), Windows and macOS.
- Covers the remote: volume, mute, power and standby, input, output, filters, brightness, polarity, PEQ preset, display mode. Screen off has no direct command; see `protocol-findings.md`.
- Extras the remote doesn't have: live status, balance, output level, preamp or DAC mode, timeouts, app-side scenes, keyboard volume keys, and a volume ceiling.

## Decisions

### Toolkit: Slint

- All Rust, in this workspace, calling `topctl-device` directly with no IPC layer, no webview and no JavaScript toolchain.
- License: Slint's royalty-free license for desktop apps. The About dialog credits Slint. topctl's own code stays MIT OR Apache-2.0.
- Widgets are drawn by Slint in one of its styles (Fluent, Cupertino, Material or Cosmic), not native controls.

### Tray

- Linux: `ksni` (StatusNotifierItem over D-Bus, pure Rust). It supports click and scroll on the icon, so scrolling changes the volume. Use `default-features = false, features = ["blocking", "async-io"]`: its default `tokio` feature clashes with the `async-io` zbus that Slint's accessibility stack brings in (found in G0).
- Windows and macOS: `tray-icon`.
- On Wayland an app can't place a window next to the tray icon. The window opens where the compositor puts it.

### Packaging

- v0.5.0: from the release workflow, a plain Linux x86_64 binary, `Top Control.app` for Apple silicon (zipped; signed with the Developer ID and the hardened runtime by `packaging/macos/make-app.sh`, notarized and stapled by `packaging/macos/notarize.sh`) and a Windows x86_64 `.exe`; on Linux also `scripts/install-gui.sh` (binary in `~/.local/bin`, desktop entry and icons under `~/.local/share`).
- Later: `cargo-packager` for `.msi` on Windows, `.dmg` on macOS, AppImage or `.deb` on Linux.
- Platform code signing: the macOS release is Developer ID signed (team 63N2FKR9M9) and notarized. release.yml imports the certificate (secrets MACOS_CERT_P12, MACOS_CERT_PASSWORD, MACOS_TEAM_ID) into a throwaway keychain with Apple's Developer ID G2 intermediate, pinned by SHA-256, and notarizes with an App Store Connect API key (NOTARY_KEY_P8, NOTARY_KEY_ID, NOTARY_ISSUER_ID); a tag build fails without them. Local builds stay ad-hoc signed. The Windows `.exe` is unsigned for now; a free open-source signing service (SignPath Foundation) is the likely route once the repo is public. The minisign signatures remain what the updater trusts first.

### Autostart

On by default (Settings, "Start at login"; `prefs.autostart` in `gui.toml`). `src/autostart.rs` makes the login item match the setting at every start and whenever the setting changes, so the first run with the default creates it and turning it off removes it.

- Linux: an XDG autostart entry, `~/.config/autostart/dev.aldis.topcontrol.desktop`, with `Exec=<this binary> --hidden`. The path is the binary that is running, so it is the installed one when started from the menu or the installer.
- A development build never writes the entry, and the Settings window says so. `src/devbuild.rs` defines it, and the updater uses the same rule: a binary directly in `target/<profile>/` or `target/<triple>/<profile>/` (or `examples/` under one), where `<profile>` is `debug` or `release`. A binary inside an app bundle counts by where the bundle is, so make-app.sh's `target/release/Top Control.app` is one. Anything deeper under `target/` is not, since a false positive would silently turn off autostart and updates.
- A `--hidden` launch while a copy is already running exits quietly instead of showing the window, so the login entry and a user service can coexist.
- macOS: a per-user LaunchAgent, `~/Library/LaunchAgents/dev.aldis.topcontrol.plist` (mode 0644, written atomically), with `ProgramArguments` = this binary and `--hidden`, `RunAtLoad` and no `KeepAlive`, so quitting keeps the app quit. launchd reads that folder at login, so the app never calls `launchctl`: loading the agent now would only start a second copy, and deleting the file is enough to keep the next login from starting one. macOS 13 and later announce the new item ("Background Items Added") and list it in System Settings, General, Login Items, where the user can turn it off; the app can't see that switch. The path is the running binary, normally `/Applications/Top Control.app/Contents/MacOS/topcontrol`. If the app (or a bare binary) moves, the agent points at nothing and the next login silently starts nothing, until the app is opened once from its new place and rewrites it. The bundle `make-app.sh` leaves in `target/<profile>/` counts as a development build (`src/devbuild.rs`, the same rule the updater uses), so opening it there writes no agent; copy it to `/Applications` first. A copy that Gatekeeper runs from a temporary App Translocation folder writes no agent and says so. `SMAppService` is left out: it needs Objective-C calls, and the crate denies unsafe code.
- Windows: the value `Top Control` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, `"<this binary>" --hidden`, through Microsoft's `windows-registry` crate (safe API, no unsafe code here). If the user turns the entry off in Task Manager (Startup apps), Windows keeps the value and skips it; the app can't see that either.
- On every platform the login entry passes `--hidden`, so a login start shows only the tray icon (the menu bar item on macOS, the notification-area icon on Windows) and the Settings switch reads "Start at login (in the tray)". If the tray can't be created, the window opens instead.

### Unsafe code

The crate denies `unsafe`. Four files allow it: `src/macos/ffi_audio.rs` (CoreAudio), `src/macos/ffi_keys.rs` (the CGEventTap that takes the volume keys), `src/win/ffi_audio.rs` (WASAPI over COM) and `src/win/ffi_keys.rs` (the WH_KEYBOARD_LL hook). Neither objc2 0.3 nor the `windows` crate has safe wrappers for these calls. Each `unsafe` block carries a `// SAFETY:` comment saying why it holds. Everything that can be pure lives outside those files and is tested on every platform: key decoding (`src/macos/sysdef.rs`, `src/win/vk.rs`), matching the E50 II, the OS-volume hold's decisions (`src/ctl.rs`) and sleep detection (`src/wake.rs`).

### Updates

On by default (Settings, "Install updates automatically"; `prefs.auto_update`). `src/update.rs`:

1. About a minute after startup, then every 24 hours (and on "Check now"), it fetches `https://api.github.com/repos/maldis018/topcontrol/releases/latest`. That endpoint never returns drafts or pre-releases.
2. If the tag (`vX.Y.Z`) is newer than the running version, it looks for this platform's asset (`update::asset_name`: `topcontrol-linux-x86_64`, `topcontrol-macos-aarch64.app.zip` or `topcontrol-windows-x86_64.exe`), `SHA256SUMS`, `SHA256SUMS.minisig` (Ed25519) and `SHA256SUMS.minisig2` (SLH-DSA) in the release (`update::pick_update`). A newer release missing any of the four is an error.
3. It downloads `SHA256SUMS` and its two signatures, each with a size limit, and checks the Ed25519 signature, then the SLH-DSA signature, each against its public key built into the app and each with the trusted comment exactly `v<version> SHA256SUMS`. (A build missing either public key would stop before this and only show the release as available: "automatic install needs release signing, which isn't set up yet; download it from the Releases page".)
4. It downloads the asset, with a size limit, and checks its SHA-256 against the asset's line in the verified list: exactly one line must name it, and any malformed line fails the update. Then it runs the download with `--version` and checks it prints exactly `topcontrol <version>` (on macOS, the binary inside the unpacked bundle).
5. It puts the new copy in place, per platform (below), then the app shuts down cleanly (volume keys handed back, DAC session closed), releases its single-instance claim and starts the new copy, hidden if the window was hidden.
   - **Linux:** writes the new binary next to the old one and renames it over it, then re-executes itself (`exec`, so a systemd service keeps its PID).
   - **Windows:** a running `.exe` can't be renamed over or deleted, but it can be renamed. The new binary is written next to the old one as `.topcontrol-<version>.new.exe` and checked, the running `.exe` is renamed to `<name>.old`, the new one renamed into its place (if that fails, the old one is renamed back), and the new copy is spawned (with `--restarted`) before this one exits. The new copy waits up to 20 seconds for the exiting one to release the single-instance lock (`src/instance.rs`: a lock file plus a loopback TCP port, written to `instance.port`, for the "show the window" request) instead of handing over to it, then deletes `<name>.old`, retrying for up to 20 seconds while the old process finishes exiting. The release build is a GUI-subsystem program (`windows_subsystem = "windows"`, release builds only), so no console window opens; its `--version` still reaches the updater through a pipe, and its log goes to `%LOCALAPPDATA%\topcontrol\topcontrol.log` as well as stderr (`src/logfile.rs`; lines are held in memory until the single-instance check: the copy that runs then rotates the log, a second copy handing over appends to the running copy's log without rotating it, and a `--version` run writes nothing).
   - **macOS:** replacing `Contents/MacOS/topcontrol` in place would break the bundle's code seal, so the asset is the whole `Top Control.app`, zipped by release.yml with `ditto -c -k --keepParent` after `make-app.sh` signs it and `notarize.sh` staples the notarization ticket. The running bundle is found from the executable's path (`<bundle>.app/Contents/MacOS/topcontrol`). The verified zip is written to a staging directory next to the bundle (`.topcontrol-update-<version>`), unpacked with `ditto -x -k` (not a zip crate: `ditto` made the archive, keeps the symlinks, modes and extended attributes the seal depends on, and adds no dependency; the zip's signatures are checked before it runs), checked with `codesign --verify --strict`, for the same Team ID as the running bundle (an ad-hoc signed copy, a local build, accepts any; a Developer ID signed one never accepts an ad-hoc or other-team update), and with `--version`, then the running bundle is renamed into the staging directory, the new one renamed to its path (undone if that fails), and the staging directory, with the old bundle, deleted. If undoing it fails too, the staging directory is kept, since `old.app` in it is then the only copy of the app, and the error says where it is. The next start removes any staging directory an interrupted update left. The restart is `exec` of the same path, which now holds the new bundle's binary. `exec` rather than `open -n`, because it keeps one copy: the instance lock and socket (`src/instance.rs`) are close-on-exec, so the lock is free the moment the new image starts in the same process, while a copy started by `open -n` would find the exiting one still holding the lock and hand over to it.

Rules:

- **No telemetry.** Requests carry a generic user agent (`topcontrol-updater`), no version, OS or machine details, and nothing is reported back. The only optional extra is `TOPCONTROL_GITHUB_TOKEN`, sent as a bearer token if the user sets it (for testing against a private repo). It is never forwarded on GitHub's redirect to its download host.
- **Private repo, or no release yet:** GitHub answers 404, which the app treats as "no release published yet" and checks again a day later. No error is shown.
- **Can't replace itself** (a development build, or an install directory it can't write, such as a package manager's `/usr/bin`): it says an update is available and leaves the binary alone. On macOS that also covers a copy not running from an app bundle, a bundle under a cargo `target/` directory (where `make-app.sh` builds it), a bundle macOS translocated (a quarantined app opened where it was downloaded runs from a read-only copy), and a bundle whose folder isn't writable, such as `/Applications` without write access. On Windows, a folder such as `Program Files`.
- **Signatures, hybrid:** the release workflow lists every release file's SHA-256 in `SHA256SUMS` and signs that one file twice, with the same trusted comment `v<version> SHA256SUMS`; an install needs both signatures to verify. One signed list instead of signatures on every file keeps a release to its binaries plus three files, and covers each binary just as well, since its SHA-256 is in what is signed. Releases up to v0.6.0 signed every file (`<file>.sha256`, `.minisig`, `.minisig2`); builds from v0.6.1 on read only the list, so they can't update to one of those releases, which only matters for a downgrade.
  - **Ed25519**, `SHA256SUMS.minisig`: Ubuntu's minisign with the secret `MINISIGN_SECRET_KEY`. Public key `update::MINISIGN_PUBLIC_KEY` (key ID `5FA5F4B3B6B801B5`), checked with `minisign-verify`.
  - **SLH-DSA-SHA2-128s** (FIPS 205, post-quantum), `SHA256SUMS.minisig2`: the official minisign 2.0.0 Linux binary, pinned by SHA-256 and checked against its author's Ed25519 key, with the secret `MINISIGN2_SECRET_KEY`. Public key `update::MINISIGN2_PUBLIC_KEY` (key ID `B8001DA74845F7CB`), checked with RustCrypto's `slh-dsa` (pure Rust) in `update/minisig2.rs`, which also documents the format.
  - **Why both:** minisign 2.0.0 (released 2026-12-05) and slh-dsa 0.2.0 (2026-12-03) are days old, so a bug in either, or a break of either scheme, must not be enough to let a bad update through. Ed25519 is the long-proven half; SLH-DSA keeps updates safe if Ed25519 falls to a quantum computer.
  - Both public keys are built in from v0.5.0 on and published in the README. If either constant were `None`, the app would check for updates but never install one, since a SHA-256 from the same release only protects against corruption, not against a compromised release.
  - The trusted comment ties each signature to one release, so a signed list from an older release can't be passed off as this one's. The list ties each SHA-256 to one asset name, so a signed `topctl` can't be passed off as the GUI.
  - **Keys:** the secret keys are kept outside the repo (a password manager and the repo secrets). A replacement Ed25519 key must be generated with `minisign -G -E`, because minisign 2.0 defaults to SLH-DSA, which minisign-verify 0.3 and Ubuntu's minisign can't read; a replacement SLH-DSA key is `minisign -G` with minisign 2.0. Changing either key needs a release signed with the old keys that builds in the new one.
- **Release signing is mandatory for tags:** a tag build of the release workflow fails if either secret is missing, and it verifies every signature it made against the public keys in `update.rs`, so a secret that doesn't match them fails too. A manual (`workflow_dispatch`) run skips signing with a warning. CI checks that the asset names, `SHA256SUMS` with its `.minisig` and `.minisig2`, and the trusted comment in `update.rs` still match what the release workflow produces.
- **cargo-packager's updater** was considered. It replaces AppImage, `.app` and installer formats, not a plain binary in `~/.local/bin`, and brings an async HTTP stack. It fits once the app ships through `cargo-packager`; until then the small updater above does the job with `ureq`, `sha2`, `minisign-verify` and `slh-dsa`.
- **Other platforms** (Linux on ARM, Intel Macs, Windows on ARM): `update::asset_name` returns `None`, so no update is attempted, and Settings says "Automatic updates aren't available on this platform."
- **Signing on macOS and Windows:** macOS releases are Developer ID signed and notarized, and the updater also requires the new bundle's Team ID to match. The Windows `.exe` is unsigned. The minisign signatures are what the updater trusts first on every platform.

### Architecture

- New crate `crates/topcontrol`.
- A device thread owns the `Session` and handles discovery, reconnects after unplugging, and standby (the HID channel stays up in standby). It sends events to the UI and takes commands back.
- Writes go through the same `Session::write` and safety checks as the CLI. The safety rules (the jump guard; DAC mode and high level need mute first) live in `topctl_device::guard`, shared by the CLI and the GUI. The jump guard takes its limit from the caller: the CLI always passes 6 dB, the GUI the user's setting (`Limits::max_raise`), the same value its volume planning in `topctl_device::volume` uses.
- Each confirmed write takes about 200 ms (snapshot read, echo, snapshot read). Key repeat (every 40 ms on KDE) and fast scrolling are faster than that, so the device thread coalesces queued volume steps into one write (G0).
- The workspace forbids unsafe code, but the code `slint!` generates carries `#[allow(unsafe_code)]`, so the GUI crate sets `unsafe_code = "deny"` instead of inheriting `forbid`.
- The GUI and the CLI can each hold their own session at once (tested 2026-12-05: two `watch` sessions, one on the since-removed hidraw backend and one on hidapi, ran for 30 s while a third client read and wrote; both saw every change). No IPC between them is needed.

### Volume model

Tested on 2026-12-05: there are three volume stages before the amp, and the OS can't drive the panel volume natively. See `protocol-findings.md`.

1. **The panel volume is the only volume control.** The DAC stays in preamp mode and the amp is set once (low gain, DAC low output level). The panel volume is what the IR remote and the display use (the E50 II has no volume knob), and it works on every input.
2. **Volume keys control the DAC only while the E50 II is the default output device.** On by default. With any other default device, the keys work as normal on the OS volume. Each press is one or two scale steps (configurable): 0.5 dB or 1 dB above -50 dB, but the DAC's scale only has 1 dB steps below -50 dB, so there a step is 1 dB or 2 dB.
3. **The OS volume is held at 100%** for the E50 II while the app runs. That covers the OS slider and the DAC's USB volume control. If anything moves it, the app puts it back (within about 60 ms in G0). The app shows a warning if it can't hold it.
   - **Hearing safety:** putting the OS volume back up is a sudden gain (35% is about -27 dB, so going to 100% is 27 dB louder). The app never raises the OS volume until the DAC has been lowered by at least the same amount (or is muted), confirmed by a fresh snapshot. If that fails, it leaves the OS volume alone and warns. This matters most on first start, when the OS volume is usually well below 100%.
   - **DAC mode:** the DAC's level is fixed and can't be lowered, so the device thread answers the hold's request (`Cmd::LowerBy`, reply `Lowered`) with Muted or Fixed instead: muted, raising the OS volume is silent and goes ahead; unmuted, the hold leaves it and shows a notice, not a warning. Lowering an OS volume above 100% always goes ahead. The app re-runs the hold when the DAC connects, mutes or changes mode, since PulseAudio sees no event then. With the sub-option "In DAC mode, the volume keys set the OS volume", the hold pauses and the volume keys go back to Plasma while in DAC mode; leaving DAC mode lowers the DAC by the OS volume's deficit before putting it back to 100%. Logic and tests: `hold_plan` in `src/ctl.rs`.
   - When the user drags the OS slider down, the hold lowers the DAC by the same amount before putting the slider back, so the slider acts as a volume-down control and the level never jumps. (Proposed after G0; to confirm.)
   - Keys the app doesn't take over still move the OS volume: on KDE, Shift+Volume Up and Down (1% steps). With the rule above, Shift+Down becomes a small DAC step down and Shift+Up does nothing. Taking over the Shift variants too is an option.
4. **On-screen display:** the OS volume popup would always say 100%, so the app shows its own popup with the DAC volume (on KDE, Plasma's popup if it's available to apps).
5. **Live updates:** remote and key changes show at once, from the DAC's change reports.
6. **Safety:** the jump guard and a user-set volume ceiling apply to every change the app makes, keys included. DAC mode and high output level still require mute: the app mutes the DAC itself first, then switches and says so in a banner (the CLI refuses instead, unless `--allow-jump`).
   - **Jump limit:** Settings, Volume safety: "Raise the volume by at most N dB at a time", on at 6 dB by default. N is 1 to 30 dB in 0.5 dB steps (1 dB is the least that still allows a raise below -50 dB, where the scale's steps are 1 dB). A number out of range is put back and the field says so. Saved in `gui.toml` `[limits]` as `jump_limit` and `max_jump_db`; files from before load with it on at 6 dB.
   - Turning the switch off doesn't turn the limit off: it asks first ("Turn off the volume jump limit?"), with Cancel as the default (Enter, Escape and closing the dialog all cancel). On macOS and Windows that's the system's own alert (NSAlert as a sheet on Settings, TaskDialog owned by Settings, through `rfd`; `alert.rs`), with Cancel as the first button because both systems make the first button the default. TaskDialog's own button labels need Common Controls 6, so the Windows build embeds a manifest with only that dependency (`build.rs`, `embed-manifest`). Linux has no system alert, so it shows the app's `JumpOffDialog` window (warning icon, fixed size), which also holds the wording the alerts use. Only "Turn off" turns it off, and while it's off Settings says so in the warning color. The number is kept for when it's turned back on, which needs no dialog. The ceiling still holds with the limit off, so the worst case is one change to the ceiling.
   - The controls are disabled until the first connection has set the limits, so changing them can't stand in for the first-run ceiling (the level the DAC is at).
7. **First-run setup:** a short gain-staging guide (OS 100%, DAC low output level, amp low gain, set the amp once with the DAC at about -30 dB).

### Scenes

- App-side named scenes, applied one setting at a time through the normal guarded writes.
- The DAC's own scenes stay on the deny list. Their contents can't be read and recall can re-enumerate USB.

## Per-platform work (Linux checked in G0; Windows and macOS still to check)

| | Linux (KDE) | Windows | macOS |
|---|---|---|---|
| Tray | `ksni`: left click toggles the window, scroll changes the volume, middle click mutes | `tray-icon` in the notification area: left click toggles the window, right click opens the menu; no scroll or middle click (tray-icon has neither) | `tray-icon` in the menu bar: a click opens the menu; monochrome template icon that follows light and dark mode; no scroll or middle click |
| Volume keys | KGlobalAccel over D-Bus (tested in G0). Clear plasma-pa's `kmix` actions `increase_volume`, `decrease_volume` and `mute` with `setForeignShortcutKeys`, then bind the keys to the app's own actions; reverse it when the default output changes or the app quits. kglobalaccel saves both to `kglobalshortcutsrc`, so the app also restores Plasma's keys at startup in case it crashed. The XDG GlobalShortcuts portal can't do this: it needs an app id from an installed `.desktop` file, waits for the user in a dialog, and never takes keys another component holds. | Low-level keyboard hook (`WH_KEYBOARD_LL`) so the keys can be swallowed | Event tap for media keys; needs the Accessibility permission |
| Default output and holding volume | `pulseaudio` crate (pure Rust, MIT) over PipeWire's PulseAudio server (`pipewire-pulse`), tested end to end in G0. One connection only receives `Subscribe` events (sink and server), a second sends `GetServerInfo` (`default_sink_name`), `GetSinkInfoList` and `SetSinkVolume`. Find the E50 II sink by its `device.vendor.id` and `device.product.id` properties. | `IMMNotificationClient`, `IAudioEndpointVolume` | CoreAudio default-device listener and volume property |
| Volume popup | Plasma OSD over D-Bus, if usable; otherwise own popup | own popup | own popup |

## UI/UX

Agreed so far:

- **One main window, opened by default** (from the tray icon or at launch), with everything visible at once in sections: volume, mute, standby and scenes on the left; input, output, sound (PEQ, filters, balance, polarity) and display on the right. A gear button opens Settings.
- **No compact view** for now.
- **Closing the window hides it to the tray.** Quit is only in the tray menu.
- **Tray:** the icon shows state (normal, muted, standby, disconnected) and a tooltip with volume, input and sample rate. Left click opens the window, scroll changes volume, middle click mutes. The right-click menu has mute, standby, input, output, PEQ and scenes submenus, Open, Settings and Quit.
- **Volume control:** a full-range ruler (0 to -99 dB) with two draggable markers, like margins on a ruler. The top marker is the volume ceiling and the bottom marker is the floor. The main slider spans only floor to ceiling, for finer control where you listen. The ceiling is a hard limit for every change the app makes. Keys and scroll stop at the floor too; mute is for silence. The IR remote can still go outside the markers: the slider handle then sticks at the end and the dB reading shows the real value in a warning color.
- **Rarely used DAC settings** (preamp or DAC mode, output level, auto power-off, dim timeout) go in the Settings window for now. Revisit after the first iteration; they may move to a Device section in the main window.
- **Scenes:** "Save as scene" stores only the settings you tick. Keyboard shortcuts for scenes come in a later phase.

### Scaling

- Slint lays out in logical pixels and applies each monitor's scale factor, including fractional scaling on Wayland, so the window keeps its proportions on HiDPI and low-DPI screens.
- The window is resizable. Sections use flexible layouts with minimum sizes, and the content has a maximum width so it doesn't stretch on wide screens.
- Below about 640 logical pixels wide, the two columns stack into one, and the window scrolls if it's shorter than its content.
- The main window opens at the height that fits its content, the note banner included, and fits itself again whenever that height changes (a note appears or goes). Once the user resizes it, it stops: the user's size is saved and restored on the next launch, and position too where the platform allows (not on Wayland).
- The Settings window fits its content when it first opens.
- Both fitted heights are capped at the height of the screen the window is on, less 80 logical pixels for a panel or taskbar and the title bar, and at 1000 logical pixels. If the screen can't be found, the cap is 640 (a 1080p screen at 150% less the margin). A window shorter than its content scrolls.
- Text size follows the scale factor. Whether it also follows each OS's separate text-size setting needs checking in the prototype.

## Open questions

- None blocking.
- To decide: whether OS-slider moves should lower the DAC (proposed above), and whether to take over Shift+Volume keys on KDE.
- Still unchecked on Linux: the direction of Plasma's scroll delta with a real mouse, Plasma's own volume OSD for app use, and whether text size follows KDE's font setting.
- Volume keys and the OS-volume hold on Windows: a `WH_KEYBOARD_LL` hook that swallows the volume keys only while the E50 II is the default endpoint, `IMMNotificationClient` for default-device changes, `IAudioEndpointVolume` for the hold (and whether 100% there means the USB attenuator is at 0 dB), and key repeat against the ~200 ms write time.
- The same on macOS: a `CGEventTap` for media keys and the Accessibility permission prompt, whether macOS's own volume HUD can be suppressed, the CoreAudio default-output listener, and whether the E50 II exposes a settable master volume there.
- Both: whether the E50 II's USB volume moves with the OS slider (it didn't on Linux).

## Milestones

- G0 prototype: Slint plus `ksni` event loops together, volume keys, default sink and volume hold via the `pulseaudio` crate. Linux done; Windows and macOS still to do.
- G1 to G3 (Linux, in v0.5.0): tray and main window, live status, reconnect, volume keys, OS-volume hold, ceiling and floor, all settings, app-side scenes.
- G4: autostart and auto-update are in v0.5.0 on Linux, macOS and Windows; packaging (`cargo-packager`) and the first-run guide are still to do.
- macOS and Windows in v0.5.0: window, tray, start at login and updates. All tested on Windows hardware; on a Mac, the window and signing are, the rest not yet.
- Not yet: own volume popup (OSD), keyboard shortcuts for scenes, volume keys and the OS-volume hold on Windows and macOS.
