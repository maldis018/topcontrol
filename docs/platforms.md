# Platforms

The hidapi transport is used on every platform except Android, through [hidapi-rs](https://github.com/ruabmbua/hidapi-rs) 2.6.7. On Android a front end supplies the USB I/O through the callback transport instead (see [Android](#android)).

| platform | hidapi backend | how the DAC is found |
|---|---|---|
| Linux | `linux-native-basic-udev`: pure Rust, reads `/dev/hidraw` and sysfs. No C, no libudev, no libusb (libusb would also detach the kernel driver) | hidapi enumeration: VID `152a`, PID `8750`, usage page `0x0001`, usage `0x0000` |
| Windows | the hidapi 0.15 C library, built by the `hidapi` crate | as Linux |
| macOS | the same C library, IOKit backend, non-exclusive open (`macos-shared-device`) | as Linux |

Opening the control channel then checks its report descriptor (see below).

Until v0.5.0 Linux had a second, hand-written backend that read `/dev/hidraw` and sysfs directly. It was removed before the first release, once the hidapi path passed the same hardware tests on Linux, so all three platforms share one transport and one discovery path. CI fails if the Linux build ever pulls in libudev, libusb or a C hidapi found through `pkg-config`.

The transport sits behind the `FrameReader` / `FrameWriter` traits. Every write is a `GuardedBytes`, which only exists for a frame that passed `check_outgoing`, and the writer re-checks it right before the OS call. Nothing sends feature reports, control requests or DFU requests; `tests/no_forbidden_calls.rs` fails the build if the hidapi calls that could do so appear in the source.

## Android

An Android app can't open `/dev/hidraw` (it gets the device from `UsbManager`), and hidapi's build script fails for Android targets, so `topctl-device` leaves out hidapi, discovery and the `open*` helpers there (`cfg(not(target_os = "android"))`). The front end supplies the USB I/O through `transport::callback`:

- It reads interrupt IN reports and hands each to a `ReportFeeder`. Longer reports are cut to 16 bytes and shorter ones zero-padded. Closing or dropping every feeder ends the session's reader with an error, as an unplug would.
- It implements `ReportSink`, which receives exactly the 16 frame bytes (the report without the leading report ID 0) to send as one interrupt OUT transfer. Like the hidapi writer, the callback writer takes only a `GuardedBytes` and re-checks it with `check_outgoing` before calling the sink, so the sink never sees a refused frame.
- `callback_transport(sink)` returns the reader and writer for `Session::open`, plus the feeder.

There is no report-descriptor check on this path: the front end picks the interface itself. CI checks (`cargo check` and clippy, no NDK needed) that `topctl-proto` and `topctl-device` still build for `aarch64-linux-android`, and `tests/no_forbidden_calls.rs` scans the callback transport like the hidapi one.

## Selecting the control interface

The E50 II (V1.69) has two HID interfaces:

- Interface 3, the control channel. Its report descriptor is Generic Desktop page (`0x01`), usage `0x00`, one collection with 16-byte input and output reports of vendor data and no report IDs.
- Interface 4, consumer control (page `0x0C`, usage `0x01`): play, pause, next, previous. Never used.

Discovery picks the entry with usage page `0x0001` and usage `0x0000` as the control channel. If a platform reports no usages (page 0), interface 3 is used instead. Entries with the same path are listed once (macOS lists one entry per usage pair).

`--device` takes the `node` printed by `topctl list`: `/dev/hidrawN` on Linux, a path like `\\?\HID#VID_152A&PID_8750&MI_03#...` on Windows, or `DevSrvsID:...` on macOS. `--serial` matches the USB serial string on every platform.

## Report-descriptor check

On top of the VID, PID, usage and interface matching, opening an interface reads its HID report descriptor with `HidDevice::get_report_descriptor` and compares it byte for byte with the control channel's descriptor for that platform (`CONTROL_DESCRIPTOR` and `CONTROL_DESCRIPTOR_WINDOWS_REBUILD` in `crates/topctl-device/src/discover.rs`). So a firmware update that changes the control channel's layout, or a `--device` that names some other interface, is refused instead of talked to. The call asks the OS, not the device, so it is the one descriptor call `tests/no_forbidden_calls.rs` allows.

| platform | where the descriptor comes from | on a mismatch |
|---|---|---|
| Linux | the kernel's cached copy (sysfs `report_descriptor`), exactly what the device sent | refuse to open |
| macOS | the IOKit `ReportDescriptor` property, exactly what the device sent | refuse to open |
| Windows | rebuilt by hidapi from the HID driver's preparsed data: the same items in another order (35 bytes, not the device's 27) | refuse to open |

The Windows form was read from a real E50 II (V1.69, Windows 10.0.26300, hidapi 2.6.7, 2026-12-07): `05010900a10119012908150025ff75089510810219012908150025ff750895109102c0`. It declares exactly the items of the device's descriptor, which a unit test checks. If a hidapi upgrade changes how Windows rebuilds it, opens there are refused with both descriptors in the error, and `CONTROL_DESCRIPTOR_WINDOWS_REBUILD` needs updating.

Verified on Linux (V1.69, 2026-12-06): the control channel opens, and the consumer-control interface (`/dev/hidraw9`, a 29-byte descriptor on page `0x0C`) is refused. The `refuses_a_non_control_interface` hardware test checks this.

## Report IDs (from the hidapi 0.15 source vendored in hidapi-rs 2.6.7)

The device uses no report IDs. hidapi's convention is that writes always start with the report ID (0 here), and reads of unnumbered reports do not.

| | write | read |
|---|---|---|
| Linux (`linux_native.rs`, hidraw node) | 17 bytes (`00` + 16-byte frame) passed to the kernel; returns 17 | 16 bytes, no ID byte |
| Windows (`windows/hid.c`) | `hid_write` needs at least `OutputReportByteLength` bytes (17 here: 16 + 1 for the ID) and zero-pads shorter buffers; `WriteFile` returns 17 | `ReadFile` returns `InputReportByteLength` (17) bytes with a leading `00`; `hid_read_timeout` strips it, so 16 bytes come back |
| macOS (`mac/hid.c`) | `set_report` sees `data[0] == 0`, drops it and calls `IOHIDDeviceSetReport` with 16 bytes; returns 17 | the IOKit input callback queues the 16-byte report as is |

So topctl sends the same 17 bytes everywhere and expects exactly 17 back from the write. On reads it takes 16 bytes as they come, and as a defense strips a leading `00` from a 17-byte read in case a backend ever passes the ID through. An all-zero idle report stays all-zero either way, and real frames start with `22 33`, so the strip can't corrupt a frame.

Other platform notes from the same source:

- macOS keeps at most 30 queued input reports per handle and drops the oldest. At about 1750 idle reports a second the reader thread has to keep pace, or real frames are lost. The `keeps_up_with_idle_stream` hardware test does five back-to-back 49-frame settings reads to catch that.
- Windows sets the driver's input buffer to 64 reports (`HidD_SetNumInputBuffers`) and opens with `FILE_SHARE_READ | FILE_SHARE_WRITE`.
- hidapi-rs opens macOS devices exclusively unless built with `macos-shared-device`, which topctl enables so it behaves as on Linux and Windows (other apps can still open the DAC).
- hidapi's `HidDevice` is `Send` but not `Sync`, so the hidapi transport opens two handles, one for reading and one for writing, instead of sharing one behind a lock that a 1750-per-second reader could hog.

## What Linux hardware testing covers

`TOPCTL_HW=1 cargo test -p topctl-device --test hardware -- --ignored` runs the hardware tests against a real DAC through the same hidapi-rs code Windows and macOS use above the OS layer: discovery by usage, the descriptor check, the two-handle transport, read normalization and the write path. Verified 2026-12-06 on V1.69 on Linux: every hardware test passes, including the mute and input write round trip (`TOPCTL_HW_WRITE=1`), and every CLI write kind round-trips. The idle-report rate matched the old hidraw backend (about 1757/s, measured 2026-12-05).

It does not cover the Windows report-ID handling, Windows enumeration or the Windows rebuilt descriptor; those still need a run on a real Windows machine. macOS was verified separately on V1.69 (Apple silicon, macOS 27.2.1, 2026-12-07): enumeration lists each interface once, the IOKit descriptor matches `CONTROL_DESCRIPTOR` and the consumer-control interface is refused, every hardware test passes including the mute and input round trip, and the reader keeps up with the 30-report queue at about 1400 to 1800 idle reports a second. The shared open lets topctl and the desktop app use the DAC at the same time; every open handle receives every input report, so `topctl watch` also prints the replies to other processes' queries.

## Status per platform

| platform | builds in CI | read-only on hardware | writes on hardware |
|---|---|---|---|
| Linux | yes | yes | yes (all settings) |
| Windows | yes | not yet | not yet |
| macOS | yes (arm64) | yes | mute and input |
