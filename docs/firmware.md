# Firmware updates

Commands are shown with the current binary name, `topctl`.

```
topctl firmware check [--json]        # read-only: DAC version vs Topping's latest, with release notes
topctl firmware list [--json]         # every release Topping offers for the E50 II
topctl firmware update --dry-run      # every check, then the plan; sends nothing to the DAC
topctl firmware update                # download, verify, confirm, flash
```

`firmware update` options: `--file PATH` (a local `.bin`), `--version V` (a specific release from the catalog), `--reinstall` (same version again), `--allow-downgrade`, `--allow-unlisted` (a `--file` image whose MD5 is not an official release), `--recover` (the DAC is stuck in DFU mode after a failed flash), `--yes` (skip the confirmation).

## No backup

The DAC cannot read its firmware back (DFU `UPLOAD` returns nothing), so a flash cannot be undone and the old firmware cannot be saved first. If a flash fails, the DAC stays in DFU mode and the fix is to flash again. Do not unplug or power off the DAC while it flashes. Ctrl-C is ignored during the flash for the same reason.

## What it checks before flashing

1. Over HID: the DAC's firmware version, its serial, and that it is in **UAC2** mode (the UAC1 build has no DFU interface; Topping's web app refuses UAC1 too).
2. The image:
   - downloaded: Topping's catalog entry must be an official release for `e50ii` named `E50II_FW*.bin`, the URL must be HTTPS on `toppingaudio.com`, and the file's size and MD5 must match the catalog;
   - `--file`: its MD5 must match an official release (Topping's catalog, or the built-in list when offline), unless `--allow-unlisted`;
   - either way: two xcore tile images with the known header layout. The payload is encrypted and signed by Topping, so the DAC itself rejects a modified image; these checks catch the wrong file.
3. Version: the same version needs `--reinstall`, an older one `--allow-downgrade`.
4. Over USB: exactly one E50 II with the same serial, with a DFU interface in normal (runtime) mode, reporting the same version as over HID.
5. Surroundings (Linux): the Top Control app is not running, no other program has the DAC's USB device node open (dfu-util, a WebUSB page, another flasher), and the kernel has logged no `-71` or "clock source ... is not valid" errors for the DAC since it last connected. Those errors are how a stuck DAC shows itself (below).
6. The summary names the current and new versions and the image's MD5, and warns when Topping marks a release as resetting the DAC to factory settings.
7. Confirmation: type `flash` (or pass `--yes`). Without a terminal and without `--yes`, it refuses.

## Before you update

The first real flash (2026-12-05) failed twice before it worked, and the DAC dropped off USB once more on 2026-12-06. Each time it was stuck in the same state:

- **Cause:** any DFU request sent in normal mode before `0xF2` (a status query from `dfu-util -l`, an earlier probe). The DAC answers once and then ignores every DFU request until it is power-cycled.
- **What it looks like:** the DAC stays listed and HID control still works, so it looks fine. The next time audio starts, the kernel logs `clock source 41 is not valid` and `err -71`, and the DAC can drop off USB.
- **What worked:** a power cycle, then `0xF2` as the very first request, with nothing else talking to the DAC.

So, just before updating:

1. Switch the DAC off and on.
2. Quit the Top Control app and pause audio.
3. Run nothing else that talks to the DAC over USB first.
4. Run `topctl firmware update` straight away.

The tool checks what it can (step 5 above), waits 2 s after its last HID read before sending `0xF2`, and if `0xF2` gets no answer and the DAC never enters DFU mode, it says the DAC was already stuck and sends nothing more.

## The flow

Topping's own sequence (the WebUSB client in TOPPING Home's web app), ported from the Python tool that flashed this DAC from V1.46 to V1.69 on 2026-12-05:

1. Class request `0xF2` to the DFU interface. It must be the first DFU request since the DAC enumerated: a `GETSTATUS` in normal mode wedges the DAC until it is power-cycled. The code enforces this: a normal-mode handle can only send `0xF2`.
2. The DAC re-enumerates in about 1.5 s with the same VID/PID, DFU protocol 2, and the DFU interface as interface 0. It must show the same serial; one showing no serial is accepted only if it is the only E50 II connected.
3. Bring the DFU state machine to `dfuIDLE`, then `0xF4` with `wValue` 0 (select image 0).
4. `DNLOAD` in 64-byte blocks (the last zero-padded), polling `GETSTATUS` after each. Block 0 can take up to 15 minutes while the flash erases. A zero-length `DNLOAD` finishes.
5. `0xF3` to leave DFU mode. The DAC comes back in about 30 s; the new version is read from its USB descriptor.

Only these requests can be sent (`topctl_firmware::dfu::request::ALLOWED`); never `UPLOAD` or `DETACH`. The rest of the CLI cannot reach USB at all: the HID crate has no USB dependency and its deny list is unchanged, tests check both, and building without the `firmware` feature (`--no-default-features`) leaves out all USB and HTTP code.

## When it fails

The error says how far it got:

- **nothing was sent**: fix the reported problem and run it again.
- **entering DFU mode**: nothing was written. Power-cycle the DAC, wait for it to start, run `firmware update` again. If it says the DAC did not answer `0xF2`, the DAC was already stuck before the update started (see "Before you update").
- **download**: the DAC is in DFU mode with incomplete firmware. Run `firmware update --recover` with the same `--file` or `--version`. If the DAC does not respond, power-cycle it first; if it then starts normally, run a plain `firmware update`.
- **return to normal mode**: the image was written but the DAC did not come back within 120 s. Power-cycle it and check `topctl info`.

## Privacy

`check`, `list` and the download talk to `home.toppingaudio.com` and `home-download.toppingaudio.com`. Requests carry only the device code `e50ii`, the current version and a `topctl/<version>` user agent: no serial number, no account, no cookies. Topping's web app also reports finished upgrades to Topping; this tool does not. `TOPCTL_FIRMWARE_API` overrides the API root for testing.

## Platforms

| platform | `check`, `list` | `update` |
|---|---|---|
| Linux | yes | yes, with access to the USB device node (udev rule below) |
| macOS | yes | expected to work without a driver (IOKit user-space access); not yet tested on hardware |
| Windows | yes | not supported; refuses unless `--dry-run` |

### Linux

The DFU flow opens `/dev/bus/usb/BBB/DDD`, in both normal and DFU mode (same VID/PID). Install the rule in [`scripts/udev/70-topping-e50ii.rules`](../scripts/udev/70-topping-e50ii.rules):

```
sudo install -m 0644 scripts/udev/70-topping-e50ii.rules /etc/udev/rules.d/
sudo udevadm control --reload && sudo udevadm trigger
```

then replug the DAC. Running as root also works but is not needed.

### Windows

TOPPING's USB audio driver (Thesycon TUSBAUDIO, rebranded `ToppingUsbAudio`, v6.20.0 as of 2026-10-09) binds the whole device, `USB\VID_152A&PID_8750`, not one interface. Windows then creates no separate node for the DFU interface, and the same driver also matches the DFU-mode device. TOPPING Home's Windows helper flashes through that driver's API (`tusbaudioapi.dll`: `TUSBAUDIO_StartDfuDownload`, `TUSBAUDIO_GetDfuStatus`, ...), not WinUSB or libusb, and its installer requires the driver. nusb on Windows only reaches interfaces bound to WinUSB. Options:

| option | what the user does | cost |
|---|---|---|
| Use TOPPING Home or home.toppingaudio.com/firmware | nothing extra | not this tool. The current choice. |
| A backend over the installed `tusbaudioapi.dll` (future) | have TOPPING's driver installed, which most Windows owners do | no extra setup. Load the DLL the driver installed, don't ship it (Topping-licensed build). Its API header is not public, so the call signatures need reverse engineering first. |
| WinUSB via Zadig, without TOPPING's driver | uninstall TOPPING's driver, bind WinUSB to the "Topping DFU" interface (`MI_02`) | audio would use Windows' built-in UAC2 driver (no ASIO, no TOPPING Home). DFU mode re-enumerates with a different layout and probably needs a second, whole-device WinUSB binding, which can capture normal mode too and break audio until rolled back in Device Manager. Untested. |
| WinUSB via Zadig, with TOPPING's driver | replace the driver for the whole device | breaks audio, ASIO and TOPPING Home until rolled back. Not recommended. |

The device has no Microsoft OS 2.0 descriptor (USB 2.0, no BOS), so WinUSB never loads by itself.

## Testing

`cargo test -p topctl-firmware` runs the flow against a simulated DAC (`topctl_firmware::mock`): the `0xF2`-first rule (it wedges like the real one), a DAC that is already stuck, another program holding it, the pause before `0xF2`, slow erase and silent status during erase, a failed block 0 transfer, a write error (the DAC is left in DFU mode, then recovery finishes it), serial changes across re-enumeration, a second DAC on the bus, and timeouts at each stage. `TOPCTL_FIRMWARE_IMAGES=<dir>` points the image test at a folder of real `.bin` files (default `~/dev/re-topping-e50-ii-firmware/fw`); each must parse and be in the built-in list.

A real end-to-end test reflashes the version the DAC already runs, with someone at the DAC, so a newer release is kept for when the tool is proven. Name the version: without `--version`, `firmware update` installs the latest release.

```
topctl firmware update --version 1.69 --reinstall --dry-run
topctl firmware update --version 1.69 --reinstall
```
